//! Linux kernel restrictions prepared before spawning a managed program.

#![cfg(target_os = "linux")]

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use log::{debug, warn};

use crate::config::{FileRuleAccess, SandboxSpec};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const PROC_SELF_CGROUP: &str = "/proc/self/cgroup";
/// The appkeeper-owned branch that hosts every per-run leaf. It lives under an
/// ancestor that can legally distribute controllers, never under the daemon's
/// own cgroup (which always contains the daemon and therefore cannot).
const BRANCH_NAME: &str = "ak-sandbox";
/// Controllers the branch must distribute. [`select_ancestor`] guarantees the
/// ancestor lists both, so enabling them in the branch cannot fail for lack of
/// availability.
const BRANCH_CONTROLLERS: [&str; 2] = ["cpu", "memory"];
const CPU_PERIOD_US: u64 = 100_000;
/// Upper bound on cgroups waiting for their derived processes to exit. Each
/// entry is just a path; the cap keeps a pathological tree from growing the
/// daemon without bound.
const MAX_RETIRED: usize = 64;

/// Leaves whose owning run ended while members were still inside. The
/// supervisor's regular tick calls [`reap_retired`]; nothing here kills
/// processes — a leaf is removed only once its `cgroup.procs` is empty.
static RETIRED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

#[derive(Debug, Default)]
pub struct PreparedSandbox {
    landlock: Option<landlock::Prepared>,
    cgroup: Option<Cgroup>,
}

impl PreparedSandbox {
    pub fn prepare(spec: Option<&SandboxSpec>, name: &str) -> Result<Self> {
        let Some(spec) = spec else {
            return Ok(Self::default());
        };
        let landlock = spec
            .file
            .as_deref()
            .map(landlock::Prepared::new)
            .transpose()?;
        let cgroup = if spec.cpu.is_some() || spec.mem.is_some() {
            Some(Cgroup::create(Path::new(CGROUP_ROOT), spec, name)?)
        } else {
            None
        };
        Ok(Self { landlock, cgroup })
    }

    /// Join the cgroup before the UID/GID switch. Errors propagate via the
    /// exec-error pipe; the caller adds the diagnostic context.
    /// # Safety
    /// Must run in the single-threaded child before user code.
    pub unsafe fn join_cgroup_pre_exec(&self) -> io::Result<()> {
        if let Some(cgroup) = &self.cgroup {
            cgroup.join_self()?;
        }
        Ok(())
    }

    /// Restrict files after the UID/GID switch, immediately before exec.
    /// # Safety
    /// Must run in the single-threaded child before user code.
    pub unsafe fn apply_landlock_pre_exec(&self) -> io::Result<()> {
        if let Some(landlock) = &self.landlock {
            landlock.restrict_self()?;
        }
        Ok(())
    }

    pub fn is_active(&self) -> bool {
        self.landlock.is_some() || self.cgroup.is_some()
    }

    fn cleanup(&mut self) {
        if let Some(cgroup) = self.cgroup.take() {
            cgroup.cleanup();
        }
        self.landlock = None;
    }

    #[cfg(test)]
    pub fn test_cgroup_path(&self) -> Option<&Path> {
        self.cgroup.as_ref().map(|cgroup| cgroup.path.as_path())
    }

    /// Build a handle against an injected cgroup tree. Landlock is skipped:
    /// the tests here cover the resource-limit branch rule, which only needs
    /// the cgroup half and must not depend on the host kernel's ABI.
    #[cfg(test)]
    pub fn prepare_at(
        root: &Path,
        proc_file: &Path,
        spec: Option<&SandboxSpec>,
        name: &str,
    ) -> Result<Self> {
        let cgroup = match spec {
            Some(spec) if spec.cpu.is_some() || spec.mem.is_some() => {
                Some(Cgroup::create_at(root, proc_file, spec, name)?)
            }
            _ => None,
        };
        Ok(Self {
            landlock: None,
            cgroup,
        })
    }
}

impl Drop for PreparedSandbox {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[derive(Debug)]
struct Cgroup {
    path: PathBuf,
    procs: File,
}

impl Cgroup {
    fn create(root: &Path, spec: &SandboxSpec, name: &str) -> Result<Self> {
        Self::create_at(root, Path::new(PROC_SELF_CGROUP), spec, name)
    }

    fn create_at(root: &Path, proc_file: &Path, spec: &SandboxSpec, name: &str) -> Result<Self> {
        let daemon = daemon_cgroup_dir(root, proc_file)?;
        // Only runs for programs that declare `cpu`/`mem`; `prepare` gates it.
        // The leaf never goes under the daemon's own cgroup (D4): that cgroup
        // holds the daemon and can neither distribute controllers nor accept
        // an already-distributed one. It goes under our branch instead.
        let branch = ensure_branch_for(root, &daemon)?;
        let safe_name: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("sandbox: cgroup: system clock precedes Unix epoch")?
            .as_nanos();
        let path = branch.join(format!("ak-{safe_name}-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)
            .with_context(|| format!("sandbox: cgroup: cannot create {}", path.display()))?;
        #[cfg(test)]
        materialize_cgroup_dir(
            &path,
            &[("cgroup.procs", ""), ("cpu.max", ""), ("memory.max", "")],
        );

        match Self::initialize(&branch, &path, spec) {
            Ok(procs) => Ok(Self { path, procs }),
            Err(error) => {
                if let Err(cleanup) = remove_leaf(&path) {
                    warn!("sandbox: failed to clean {}: {cleanup}", path.display());
                }
                Err(error)
            }
        }
    }

    fn initialize(parent: &Path, path: &Path, spec: &SandboxSpec) -> Result<File> {
        let controllers_path = parent.join("cgroup.controllers");
        let available = fs::read_to_string(&controllers_path).with_context(|| {
            format!(
                "sandbox: cgroup: cannot read {}",
                controllers_path.display()
            )
        })?;
        // `cgroup.controllers` is the availability list for this cgroup. The
        // per-child delegation is *not* pre-judged from the parent's
        // `cgroup.subtree_control` (reading it and inferring absence is not
        // authoritative): the controller's interface file in the new leaf is.
        // Its absence is reported with the capability name by `write_limit`.
        for (requested, controller, file) in [
            (spec.cpu.is_some(), "cpu", "cpu.max"),
            (spec.mem.is_some(), "memory", "memory.max"),
        ] {
            if requested && !available.split_whitespace().any(|v| v == controller) {
                bail!(
                    "sandbox: cgroup: controller {controller:?} is not available in {} \
                     (cgroup.controllers); cannot use {file}",
                    parent.display()
                );
            }
        }
        if let Some(cpu) = spec.cpu {
            write_limit(&path.join("cpu.max"), &cpu_quota(cpu)?, "cpu")?;
        }
        if let Some(mem) = spec.mem {
            write_limit(&path.join("memory.max"), &mem.to_string(), "memory")?;
        }
        let procs = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(path.join("cgroup.procs"))
            .with_context(|| {
                format!(
                    "sandbox: cgroup: cannot open {}/cgroup.procs",
                    path.display()
                )
            })?;
        Ok(procs)
    }

    fn join_self(&self) -> io::Result<()> {
        // Fixed stack buffer: this runs after fork, so no allocation.
        let mut n = std::process::id();
        let mut buf = [0u8; 11];
        let mut pos = buf.len() - 1;
        buf[pos] = b'\n';
        loop {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        write_raw(self.procs.as_raw_fd(), &buf[pos..])
    }

    /// Non-blocking hand-off of this run's leaf. An empty leaf is removed
    /// right away; a leaf that still has members is queued for the periodic
    /// [`reap_retired`] pass, which removes it only after the whole tree has
    /// exited. Never kills anything and never sleeps.
    fn cleanup(self) {
        match procs_is_empty(&self.path) {
            Ok(true) => match remove_leaf(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                // Lost a race against a new member: keep it for the patrol.
                Err(_) => retire(self.path),
            },
            Ok(false) => retire(self.path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                warn!(
                    "sandbox: cgroup: cannot inspect {}/cgroup.procs: {error}",
                    self.path.display()
                );
                retire(self.path);
            }
        }
    }
}

// -- branch layout (add-process-sandbox 6.1–6.5) -----------------------------
//
// cgroup v2 forbids an internal-process cgroup from distributing controllers
// and a distribution cgroup from accepting members ("no internal process").
// The daemon's own cgroup always contains the daemon, so a leaf placed there
// can never get `cpu.max`/`memory.max`, whatever systemd delegates. Instead we
// walk up from the daemon's parent and reuse the first ancestor that is empty,
// already distributes `cpu` and `memory`, and is writable by us, creating our
// own `ak-sandbox` branch there. Ancestor files are only ever read.

/// Everything the selection rule needs to know about one candidate ancestor.
/// It is plain data so the rule stays pure and unit tests can fake a hierarchy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AncestorFacts {
    pub path: PathBuf,
    /// Raw `cgroup.procs` contents; whitespace-only means no member process.
    pub procs: String,
    /// Raw `cgroup.subtree_control` contents.
    pub subtree_control: String,
    /// Whether this process may create child cgroups here.
    pub writable: bool,
}

/// Why one ancestor was rejected. A level can carry several reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AncestorRejection {
    HasProcesses,
    MissingControllers {
        missing: Vec<String>,
        actual: Vec<String>,
    },
    NotWritable,
}

impl std::fmt::Display for AncestorRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HasProcesses => write!(f, "has member processes"),
            Self::MissingControllers { missing, actual } => {
                let missing = missing
                    .iter()
                    .map(|controller| format!("+{controller}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                if actual.is_empty() {
                    write!(f, "missing {missing} (cgroup.subtree_control is empty)")
                } else {
                    write!(
                        f,
                        "missing {missing} (cgroup.subtree_control lists: {})",
                        actual.join(" ")
                    )
                }
            }
            Self::NotWritable => write!(f, "not writable by this process"),
        }
    }
}

/// No ancestor qualified. Carries the nearest-first per-level reasons so the
/// start failure tells the operator exactly which level failed and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoAncestor {
    pub levels: Vec<(PathBuf, Vec<AncestorRejection>)>,
}

impl std::fmt::Display for NoAncestor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.levels.is_empty() {
            return write!(
                f,
                "sandbox: cgroup: the daemon cgroup is the cgroup v2 root; \
                 no ancestor can host the {BRANCH_NAME:?} branch"
            );
        }
        write!(
            f,
            "sandbox: cgroup: no ancestor can host the {BRANCH_NAME:?} branch (nearest first)"
        )?;
        for (path, reasons) in &self.levels {
            write!(f, "; {}: ", path.display())?;
            for (index, reason) in reasons.iter().enumerate() {
                if index > 0 {
                    write!(f, " / ")?;
                }
                write!(f, "{reason}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for NoAncestor {}

/// Pick the nearest eligible ancestor. Pure: all facts are inputs.
pub(crate) fn select_ancestor(ancestors: &[AncestorFacts]) -> Result<&AncestorFacts, NoAncestor> {
    let mut levels = Vec::new();
    for facts in ancestors {
        let reasons = rejections(facts);
        if reasons.is_empty() {
            return Ok(facts);
        }
        levels.push((facts.path.clone(), reasons));
    }
    Err(NoAncestor { levels })
}

fn rejections(facts: &AncestorFacts) -> Vec<AncestorRejection> {
    let mut reasons = Vec::new();
    if !facts.procs.trim().is_empty() {
        reasons.push(AncestorRejection::HasProcesses);
    }
    let actual = listed_controllers(&facts.subtree_control);
    let missing: Vec<String> = BRANCH_CONTROLLERS
        .iter()
        .filter(|required| !actual.iter().any(|present| present == *required))
        .map(|required| (*required).to_string())
        .collect();
    if !missing.is_empty() {
        reasons.push(AncestorRejection::MissingControllers { missing, actual });
    }
    if !facts.writable {
        reasons.push(AncestorRejection::NotWritable);
    }
    reasons
}

/// Controller names listed in `cgroup.subtree_control`. A kernel read lists
/// enabled names bare (`cpu memory`); the command syntax written by us uses
/// `+name`, so both forms parse. `-name` never appears in a read; it is
/// ignored for safety.
fn listed_controllers(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter(|token| !token.starts_with('-'))
        .map(|token| token.trim_start_matches('+').to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Resolve the daemon's own cgroup directory under `root`. Kept separate so
/// tests can inject a fake hierarchy and a fake `cgroup` file.
fn daemon_cgroup_dir(root: &Path, proc_file: &Path) -> Result<PathBuf> {
    let relative = current_cgroup(proc_file)?;
    let dir = root.join(relative.strip_prefix("/").unwrap_or(&relative));
    if !dir.is_dir() {
        bail!(
            "sandbox: cgroup: {} is not a cgroup v2 directory",
            dir.display()
        );
    }
    Ok(dir)
}

/// Facts for every ancestor of `daemon` in `root`, nearest first.
fn probe_ancestors(root: &Path, daemon: &Path) -> Result<Vec<AncestorFacts>> {
    let mut ancestors = Vec::new();
    let mut current = daemon.parent();
    while let Some(dir) = current {
        if !dir.starts_with(root) {
            break;
        }
        ancestors.push(probe_ancestor(dir)?);
        if dir == root {
            break;
        }
        current = dir.parent();
    }
    Ok(ancestors)
}

fn probe_ancestor(path: &Path) -> Result<AncestorFacts> {
    Ok(AncestorFacts {
        path: path.to_path_buf(),
        procs: read_cgroup_file(&path.join("cgroup.procs"))?,
        subtree_control: read_cgroup_file(&path.join("cgroup.subtree_control"))?,
        writable: writable_by_self(path)?,
    })
}

/// cgroupfs always exposes these files. Plain directories used by unit tests
/// may omit them; a missing file reads as empty so the rule can be exercised
/// without emulating every kernel-created file.
fn read_cgroup_file(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => {
            Err(error).with_context(|| format!("sandbox: cgroup: cannot read {}", path.display()))
        }
    }
}

/// Whether this process may create a child cgroup here, derived from the
/// directory mode and our effective identity. Read-only: unlike a create/delete
/// probe this never writes to an ancestor. The authoritative answer remains the
/// `create_dir` result, which reports its own error.
fn writable_by_self(path: &Path) -> Result<bool> {
    let meta = fs::metadata(path)
        .with_context(|| format!("sandbox: cgroup: cannot stat {}", path.display()))?;
    let credentials = self_credentials()?;
    Ok(mode_permits_create(&meta, &credentials))
}

struct Credentials {
    euid: u32,
    /// Effective GID plus supplementary groups.
    groups: Vec<u32>,
}

fn self_credentials() -> Result<Credentials> {
    let status = fs::read_to_string("/proc/self/status")
        .context("sandbox: cgroup: cannot read /proc/self/status")?;
    let mut euid = None;
    let mut egid = None;
    let mut groups = Vec::new();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            euid = rest.split_whitespace().nth(1).and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("Gid:") {
            egid = rest.split_whitespace().nth(1).and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("Groups:") {
            groups = rest
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
        }
    }
    let euid = euid.context("sandbox: cgroup: no effective UID in /proc/self/status")?;
    let egid = egid.context("sandbox: cgroup: no effective GID in /proc/self/status")?;
    if !groups.contains(&egid) {
        groups.push(egid);
    }
    Ok(Credentials { euid, groups })
}

fn mode_permits_create(meta: &fs::Metadata, credentials: &Credentials) -> bool {
    // Root bypasses directory permission bits; a read-only mount still fails
    // at create_dir and reports it there.
    if credentials.euid == 0 {
        return true;
    }
    let shift = if credentials.euid == meta.uid() {
        6
    } else if credentials.groups.contains(&meta.gid()) {
        3
    } else {
        0
    };
    // Creating a child needs write *and* search (execute) on the directory.
    (meta.mode() >> shift) & 0o3 == 0o3
}

/// Ensure the `ak-sandbox` branch exists, is empty of foreign member processes
/// and distributes `cpu` and `memory`. Re-run before every leaf creation: the
/// branch may have been removed by a daemon that exited in between.
fn ensure_branch_for(root: &Path, daemon: &Path) -> Result<PathBuf> {
    let ancestors = probe_ancestors(root, daemon)?;
    let selected = select_ancestor(&ancestors)?;
    ensure_branch(&selected.path)
}

fn ensure_branch(ancestor: &Path) -> Result<PathBuf> {
    let branch = ancestor.join(BRANCH_NAME);
    match fs::create_dir(&branch) {
        Ok(()) => {
            #[cfg(test)]
            materialize_cgroup_dir(
                &branch,
                &[("cgroup.controllers", "cpu memory\n"), ("cgroup.procs", "")],
            );
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if !branch.is_dir() {
                bail!(
                    "sandbox: cgroup: {} exists but is not a directory",
                    branch.display()
                );
            }
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("sandbox: cgroup: cannot create branch {}", branch.display())
            });
        }
    }
    let procs = read_cgroup_file(&branch.join("cgroup.procs"))?;
    if !procs.trim().is_empty() {
        bail!(
            "sandbox: cgroup: branch {} already contains member processes; \
             refusing to reuse it",
            branch.display()
        );
    }
    enable_controllers(&branch, &BRANCH_CONTROLLERS)?;
    Ok(branch)
}

/// Idempotently enable each required controller in the branch's
/// `cgroup.subtree_control`, writing only the ones still missing and reading
/// them back.
fn enable_controllers(branch: &Path, required: &[&str]) -> Result<()> {
    let path = branch.join("cgroup.subtree_control");
    let current = read_cgroup_file(&path)?;
    let enabled = listed_controllers(&current);
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|controller| !enabled.iter().any(|present| present == controller))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let command = missing
        .iter()
        .map(|controller| format!("+{controller}"))
        .collect::<Vec<_>>()
        .join(" ");
    fs::write(&path, format!("{command}\n")).with_context(|| {
        format!(
            "sandbox: cgroup: cannot enable {command:?} in {}",
            path.display()
        )
    })?;
    let after = listed_controllers(&read_cgroup_file(&path)?);
    let still: Vec<&str> = missing
        .iter()
        .copied()
        .filter(|controller| !after.iter().any(|present| present == controller))
        .collect();
    if !still.is_empty() {
        bail!(
            "sandbox: cgroup: {} did not enable {} (cgroup.subtree_control lists: {})",
            path.display(),
            still
                .iter()
                .map(|controller| format!("+{controller}"))
                .collect::<Vec<_>>()
                .join(" "),
            after.join(" ")
        );
    }
    Ok(())
}

/// Best-effort removal of the appkeeper-owned branch once the daemon stopped
/// every program and reaped its leaves (D5). A branch that still has leaves
/// (another daemon's runs, or ours waiting for the patrol) is kept; a daemon
/// that later needs it re-creates it before its next leaf.
pub fn cleanup_branch() {
    let root = Path::new(CGROUP_ROOT);
    let Ok(daemon) = daemon_cgroup_dir(root, Path::new(PROC_SELF_CGROUP)) else {
        return;
    };
    let Ok(ancestors) = probe_ancestors(root, &daemon) else {
        return;
    };
    let Ok(selected) = select_ancestor(&ancestors) else {
        return;
    };
    remove_empty_branch(&selected.path);
}

fn remove_empty_branch(ancestor: &Path) {
    let branch = ancestor.join(BRANCH_NAME);
    if !branch.is_dir() {
        return;
    }
    let procs_empty = procs_is_empty(&branch).unwrap_or(false);
    let no_children = has_child_cgroups(&branch).map(|has| !has).unwrap_or(false);
    if !(procs_empty && no_children) {
        debug!(
            "sandbox: cgroup: keeping non-empty branch {}",
            branch.display()
        );
        return;
    }
    match remove_leaf(&branch) {
        Ok(()) => debug!("sandbox: cgroup: removed branch {}", branch.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => warn!(
            "sandbox: cgroup: cannot remove branch {}: {error}",
            branch.display()
        ),
    }
}

/// True when the branch has child cgroups (other daemons' leaves or retired
/// ones). cgroupfs exposes only ordinary files besides child cgroups, so any
/// sub-directory means the branch must stay.
fn has_child_cgroups(branch: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(branch)? {
        if entry?.file_type()?.is_dir() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Simulate the files cgroupfs creates for a new directory. Test-only: plain
/// directories do not get them, and the availability checks below are
/// deliberately based on real files.
#[cfg(test)]
fn materialize_cgroup_dir(path: &Path, files: &[(&str, &str)]) {
    for (name, content) in files {
        let file = path.join(name);
        if !file.exists() {
            let _ = fs::write(&file, content);
        }
    }
}

/// Queue a cgroup leaf for deferred removal. Bounded: beyond [`MAX_RETIRED`]
/// the leaf is left in place with a warning instead of growing memory.
fn retire(path: PathBuf) {
    let mut retired = RETIRED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if retired.len() >= MAX_RETIRED {
        warn!(
            "sandbox: cgroup: too many retired cgroups; leaving {} in place",
            path.display()
        );
        return;
    }
    retired.push(path);
}

/// Remove retired leaves whose process trees have fully exited. Called from
/// the supervisor's regular tick; each pass is bounded by [`MAX_RETIRED`] and
/// performs no waiting or signals.
pub fn reap_retired() {
    let mut retired = RETIRED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    retired.retain(|path| match procs_is_empty(path) {
        Ok(true) => match remove_leaf(path) {
            Ok(()) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                warn!(
                    "sandbox: cgroup: cannot remove retired {}: {error}",
                    path.display()
                );
                true
            }
        },
        Ok(false) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            warn!(
                "sandbox: cgroup: cannot inspect retired {}/cgroup.procs: {error}",
                path.display()
            );
            true
        }
    });
}

fn procs_is_empty(path: &Path) -> io::Result<bool> {
    Ok(fs::read_to_string(path.join("cgroup.procs"))?
        .trim()
        .is_empty())
}

#[cfg(not(test))]
fn remove_leaf(path: &Path) -> io::Result<()> {
    fs::remove_dir(path)
}

/// A plain directory cannot emulate cgroupfs discarding its virtual files on
/// rmdir, so simulated leaves are removed recursively (tests only). Real
/// cgroupfs accepts rmdir with its virtual files in place, so it is tried
/// first: unit tests also exercise the real hierarchy on capable hosts.
#[cfg(test)]
fn remove_leaf(path: &Path) -> io::Result<()> {
    match fs::remove_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => fs::remove_dir_all(path),
        other => other,
    }
}

fn write_raw(fd: RawFd, mut buf: &[u8]) -> io::Result<()> {
    while !buf.is_empty() {
        let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

fn write_limit(path: &Path, value: &str, controller: &str) -> Result<()> {
    // The controller interface in the leaf is the authoritative availability
    // signal: the kernel creates it only when the controller is distributed
    // to this cgroup. cgroupfs may report EACCES rather than ENOENT for an
    // absent file, so probe it explicitly to name the capability.
    if !path.exists() {
        bail!(
            "sandbox: cgroup: controller {controller:?} has no interface at {}; it is not \
             delegated to this cgroup (parent cgroup.subtree_control lacks +{controller})",
            path.display()
        );
    }
    fs::write(path, format!("{value}\n"))
        .with_context(|| format!("sandbox: cgroup: cannot write {}", path.display()))?;
    let actual = fs::read_to_string(path)
        .with_context(|| format!("sandbox: cgroup: cannot read back {}", path.display()))?;
    if actual.trim() != value {
        bail!(
            "sandbox: cgroup: {} accepted {actual:?}, expected {value:?}",
            path.display()
        );
    }
    Ok(())
}

fn current_cgroup(proc_file: &Path) -> Result<PathBuf> {
    let text = fs::read_to_string(proc_file)
        .with_context(|| format!("sandbox: cgroup: cannot read {}", proc_file.display()))?;
    parse_current_cgroup(&text)
}

fn parse_current_cgroup(text: &str) -> Result<PathBuf> {
    for line in text.lines() {
        let mut fields = line.splitn(3, ':');
        if fields.next() == Some("0") && fields.next() == Some("") {
            let value = fields
                .next()
                .context("sandbox: cgroup: malformed unified hierarchy")?;
            let path = PathBuf::from(value);
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                bail!("sandbox: cgroup: unsafe path {value:?}");
            }
            return Ok(path);
        }
    }
    bail!("sandbox: cgroup: no v2 unified hierarchy in /proc/self/cgroup")
}

fn cpu_quota(cores: f64) -> Result<String> {
    if !cores.is_finite() || cores <= 0.0 {
        bail!("sandbox: cgroup: CPU quota must be finite and positive");
    }
    let quota = cores * CPU_PERIOD_US as f64;
    if quota > u64::MAX as f64 {
        bail!("sandbox: cgroup: CPU quota is too large");
    }
    let quota = quota.round() as u64;
    if quota == 0 {
        bail!("sandbox: cgroup: CPU quota rounds to zero");
    }
    Ok(format!("{quota} {CPU_PERIOD_US}"))
}

pub(crate) mod landlock {
    use super::*;

    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: u32 = 1;
    const EXECUTE: u64 = 1 << 0;
    const WRITE_FILE: u64 = 1 << 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_DIR: u64 = 1 << 7;
    const MAKE_REG: u64 = 1 << 8;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;
    /// Reparenting across directories (rename/link). Denied by default even
    /// when unhandled, so `rw` must handle and grant it explicitly for
    /// cross-directory renames to work at all.
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;
    const READ_ACCESS: u64 = EXECUTE | READ_FILE | READ_DIR;
    const WRITE_ACCESS: u64 = WRITE_FILE
        | REMOVE_DIR
        | REMOVE_FILE
        | MAKE_CHAR
        | MAKE_DIR
        | MAKE_REG
        | MAKE_SOCK
        | MAKE_FIFO
        | MAKE_BLOCK
        | MAKE_SYM
        | REFER
        | TRUNCATE;
    const HANDLED: u64 = READ_ACCESS | WRITE_ACCESS;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[derive(Debug)]
    pub struct Prepared {
        ruleset: File,
    }

    impl Prepared {
        pub fn new(rules: &[crate::config::FileRule]) -> Result<Self> {
            let abi = unsafe {
                libc::syscall(
                    libc::SYS_landlock_create_ruleset,
                    std::ptr::null::<u8>(),
                    0usize,
                    CREATE_RULESET_VERSION,
                )
            };
            if abi < 0 {
                return Err(io::Error::last_os_error())
                    .context("sandbox: file: Landlock is unavailable");
            }
            if abi < 3 {
                bail!(
                    "sandbox: file: Landlock ABI 3 or later is required for truncate semantics (found {abi})"
                );
            }
            let attr = RulesetAttr {
                handled_access_fs: HANDLED,
            };
            let fd = unsafe {
                libc::syscall(
                    libc::SYS_landlock_create_ruleset,
                    &attr as *const RulesetAttr,
                    std::mem::size_of::<RulesetAttr>(),
                    0u32,
                )
            } as RawFd;
            if fd < 0 {
                return Err(io::Error::last_os_error())
                    .context("sandbox: file: cannot create Landlock ruleset");
            }
            // OwnedFd closes the ruleset on every preparation error.
            let ruleset = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
            for rule in rules {
                let dir = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY)
                    .open(&rule.path)
                    .with_context(|| {
                        format!("sandbox: file: cannot open {}", rule.path.display())
                    })?;
                let allowed = READ_ACCESS
                    | if rule.access == FileRuleAccess::ReadWrite {
                        WRITE_ACCESS
                    } else {
                        0
                    };
                let path_attr = PathBeneathAttr {
                    allowed_access: allowed,
                    parent_fd: dir.as_raw_fd(),
                };
                let rc = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        ruleset.as_raw_fd(),
                        RULE_PATH_BENEATH,
                        &path_attr as *const PathBeneathAttr,
                        0u32,
                    )
                };
                if rc < 0 {
                    return Err(io::Error::last_os_error()).with_context(|| {
                        format!("sandbox: file: cannot allow {}", rule.path.display())
                    });
                }
            }
            Ok(Self {
                ruleset: File::from(ruleset),
            })
        }

        pub fn restrict_self(&self) -> io::Result<()> {
            if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe {
                libc::syscall(
                    libc::SYS_landlock_restrict_self,
                    self.ruleset.as_raw_fd(),
                    0u32,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    use std::os::fd::FromRawFd;

    #[cfg(test)]
    pub fn available_for_tests() -> Result<()> {
        Prepared::new(&[]).map(|_| ())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn constants_and_layout_match_linux_uapi() {
            assert_eq!(std::mem::size_of::<RulesetAttr>(), 8);
            assert_eq!(std::mem::align_of::<RulesetAttr>(), 8);
            assert_eq!(std::mem::size_of::<PathBeneathAttr>(), 16);
            assert_eq!(REFER, 8192);
            assert_eq!(TRUNCATE, 16384);
            assert_eq!(READ_ACCESS, 13);
            assert_eq!(HANDLED, 32767);
            // REFER is a write-side reparenting right, never a read right.
            assert_eq!(WRITE_ACCESS & REFER, REFER);
            assert_eq!(READ_ACCESS & REFER, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(cpu: Option<f64>, mem: Option<u64>) -> SandboxSpec {
        SandboxSpec {
            cpu,
            mem,
            file: None,
        }
    }

    #[test]
    fn parses_only_unified_absolute_cgroup_path() {
        assert_eq!(
            parse_current_cgroup("0::/user.slice/demo.scope\n").unwrap(),
            PathBuf::from("/user.slice/demo.scope")
        );
        assert!(parse_current_cgroup("2:cpu:/demo\n").is_err());
        assert!(parse_current_cgroup("0::/../etc\n").is_err());
        assert!(parse_current_cgroup("0::relative\n").is_err());
    }

    #[test]
    fn serializes_cpu_and_memory_limits() {
        assert_eq!(cpu_quota(2.0).unwrap(), "200000 100000");
        assert_eq!(cpu_quota(0.5).unwrap(), "50000 100000");
        assert!(cpu_quota(0.0).is_err());
        assert!(cpu_quota(f64::INFINITY).is_err());
        assert!(cpu_quota(1e-10).is_err());
    }

    #[test]
    fn cgroup_writes_limits_and_keeps_parent_unchanged() {
        let root = std::env::temp_dir().join(format!("ak-cgroup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let parent = root.join("scope");
        let path = parent.join("ak-demo-test");
        fs::create_dir_all(&path).unwrap();
        fs::write(parent.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
        // No delegation is required to be written here: an empty parent
        // subtree must neither block us nor be modified. A real cgroupfs
        // creates the interface files below; a plain test directory must
        // supply them, since the file's presence is the availability check.
        fs::write(parent.join("cgroup.subtree_control"), "").unwrap();
        fs::write(path.join("cgroup.procs"), "").unwrap();
        fs::write(path.join("cpu.max"), "").unwrap();
        fs::write(path.join("memory.max"), "").unwrap();
        Cgroup::initialize(&parent, &path, &sandbox(Some(0.5), Some(64 * 1024 * 1024))).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("cpu.max")).unwrap(),
            "50000 100000\n"
        );
        assert_eq!(
            fs::read_to_string(path.join("memory.max")).unwrap(),
            "67108864\n"
        );
        assert_eq!(
            fs::read_to_string(parent.join("cgroup.subtree_control")).unwrap(),
            "",
            "delegation is read-only: the parent must stay untouched"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cgroup_rejects_missing_controller_before_creating_limits() {
        let root = std::env::temp_dir().join(format!("ak-cgroup-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let parent = root.join("scope");
        let path = parent.join("ak-test");
        fs::create_dir_all(&path).unwrap();
        fs::write(parent.join("cgroup.controllers"), "pids\n").unwrap();
        let error = Cgroup::initialize(&parent, &path, &sandbox(Some(1.0), None))
            .unwrap_err()
            .to_string();
        assert!(error.contains("cpu"), "{error}");
        assert!(!path.join("cpu.max").exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// The parent's `cgroup.subtree_control` is not a pre-flight gate: an
    /// empty file must neither reject the leaf nor be modified. Availability
    /// is decided by the controller interface that the kernel exposes (a real
    /// cgroupfs write, exercised in the kernel tests).
    #[test]
    fn cgroup_limits_do_not_gate_on_parent_subtree_control() {
        let root = std::env::temp_dir().join(format!("ak-cgroup-subtree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let parent = root.join("scope");
        let path = parent.join("ak-test");
        fs::create_dir_all(&path).unwrap();
        fs::write(parent.join("cgroup.controllers"), "cpu memory\n").unwrap();
        fs::write(parent.join("cgroup.subtree_control"), "").unwrap();
        fs::write(path.join("cgroup.procs"), "").unwrap();
        // Present exactly as cgroupfs presents them when available.
        fs::write(path.join("cpu.max"), "").unwrap();
        fs::write(path.join("memory.max"), "").unwrap();
        Cgroup::initialize(&parent, &path, &sandbox(Some(1.0), Some(1024 * 1024))).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("cpu.max")).unwrap(),
            "100000 100000\n"
        );
        assert_eq!(
            fs::read_to_string(path.join("memory.max")).unwrap(),
            "1048576\n"
        );
        assert_eq!(
            fs::read_to_string(parent.join("cgroup.subtree_control")).unwrap(),
            "",
            "we must never write the parent's delegation state"
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// When the controller's interface file is absent (the real cgroupfs
    /// signal that the parent does not distribute it), the error names the
    /// capability instead of surfacing a bare ENOENT.
    #[test]
    fn missing_controller_interface_names_the_capability() {
        let root = temp_leaf("missing-iface");
        let missing = root.join("no-such-leaf").join("cpu.max");
        let error = write_limit(&missing, "100000 100000", "cpu")
            .unwrap_err()
            .to_string();
        assert!(error.contains("cpu"), "{error}");
        assert!(error.contains("not delegated"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn empty_sandbox_creates_no_resources() {
        assert!(!PreparedSandbox::prepare(None, "demo").unwrap().is_active());
        assert!(
            !PreparedSandbox::prepare(Some(&sandbox(None, None)), "demo")
                .unwrap()
                .is_active()
        );
    }

    // -- ownership / cleanup (add-process-sandbox 4.1) ----------------------

    fn temp_leaf(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ak-sandbox-leaf-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cgroup_for(path: PathBuf) -> Cgroup {
        fs::create_dir_all(&path).unwrap();
        let procs_path = path.join("cgroup.procs");
        fs::write(&procs_path, "").unwrap();
        let procs = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&procs_path)
            .unwrap();
        Cgroup { path, procs }
    }

    static REGISTRY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Registry tests share process-wide state; run them serially.
    fn registry_guard() -> std::sync::MutexGuard<'static, ()> {
        REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_retired(path: &Path) -> bool {
        RETIRED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|retired| retired == path)
    }

    fn retired_under(root: &Path) -> usize {
        RETIRED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|retired| retired.starts_with(root))
            .count()
    }

    /// A unique simulated leaf, removed from both the shared retirement list
    /// and the filesystem on drop. Drop also runs while unwinding, so a
    /// panicking case cannot pollute later tests.
    struct RetiredCase {
        path: PathBuf,
    }

    impl RetiredCase {
        fn new(tag: &str) -> Self {
            Self {
                path: temp_leaf(tag),
            }
        }
    }

    impl Drop for RetiredCase {
        fn drop(&mut self) {
            RETIRED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .retain(|retired| retired != &self.path);
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn dropping_the_handle_removes_the_leaf() {
        let case = RetiredCase::new("drop");
        let prepared = PreparedSandbox {
            landlock: None,
            cgroup: Some(cgroup_for(case.path.clone())),
        };
        assert!(prepared.is_active());
        drop(prepared);
        assert!(!case.path.exists(), "an idle leaf must be removed on drop");
        assert!(!is_retired(&case.path));
    }

    #[test]
    fn join_self_propagates_write_errors() {
        let case = RetiredCase::new("join");
        let procs_path = case.path.join("procs");
        fs::write(&procs_path, "").unwrap();
        let procs = OpenOptions::new().read(true).open(&procs_path).unwrap();
        let cgroup = Cgroup {
            path: case.path.clone(),
            procs,
        };
        let error = cgroup.join_self().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF));
        drop(cgroup);
    }

    /// A leaf that still has members is not removed and not waited on: it is
    /// queued for the supervisor's periodic pass, which releases it only once
    /// `cgroup.procs` is empty. This is the "derived process exits later"
    /// path required by the lifecycle spec.
    #[test]
    fn populated_leaf_is_retired_then_reaped_after_procs_is_empty() {
        let _guard = registry_guard();
        let case = RetiredCase::new("retired");
        let cgroup = cgroup_for(case.path.clone());
        fs::write(case.path.join("cgroup.procs"), "12345\n").unwrap();
        drop(PreparedSandbox {
            landlock: None,
            cgroup: Some(cgroup),
        });
        assert!(case.path.exists(), "a populated leaf must not be removed");
        assert!(is_retired(&case.path), "it must be held for the patrol");

        // Patrol while the derived process is alive: keep holding.
        reap_retired();
        assert!(case.path.exists());
        assert!(is_retired(&case.path));

        // The process tree exits; the next patrol releases the leaf.
        fs::write(case.path.join("cgroup.procs"), "").unwrap();
        reap_retired();
        assert!(!case.path.exists(), "an empty retired leaf must be removed");
        assert!(!is_retired(&case.path));
    }

    /// `ManagedProgram` removal/replacement drops the last handle; the
    /// retired leaf must stay in the shared list and still be reaped later.
    #[test]
    fn retired_leaf_survives_handle_removal_until_empty() {
        let _guard = registry_guard();
        let case = RetiredCase::new("removed");
        let cgroup = cgroup_for(case.path.clone());
        fs::write(case.path.join("cgroup.procs"), "999\n").unwrap();
        {
            let _removed_program_handle = PreparedSandbox {
                landlock: None,
                cgroup: Some(cgroup),
            };
            // End of scope models removing the instance that owned the run.
        }
        assert!(is_retired(&case.path));
        assert!(case.path.exists());
        fs::write(case.path.join("cgroup.procs"), "").unwrap();
        reap_retired();
        assert!(!case.path.exists());
        assert!(!is_retired(&case.path));
    }

    /// A program without a cgroup sandbox never enters the retirement list.
    #[test]
    fn sandbox_without_cgroup_retires_nothing() {
        let _guard = registry_guard();
        let case = RetiredCase::new("no-cgroup");
        drop(PreparedSandbox::prepare(None, "demo").unwrap());
        drop(PreparedSandbox::prepare(Some(&sandbox(None, None)), "demo").unwrap());
        assert_eq!(retired_under(&case.path), 0);
        assert!(!is_retired(&case.path));
    }

    // -- ancestor selection and branch layout (6.1–6.5) ---------------------

    fn facts(path: &str, procs: &str, subtree_control: &str, writable: bool) -> AncestorFacts {
        AncestorFacts {
            path: PathBuf::from(path),
            procs: procs.to_string(),
            subtree_control: subtree_control.to_string(),
            writable,
        }
    }

    /// A fake hierarchy that mirrors the common user-daemon layout:
    /// the daemon lives in a `.scope` inside a slice that does not distribute
    /// `cpu`; the unit above it does; the hierarchy root has member processes.
    fn fake_hierarchy(tag: &str) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("ak-cgroup-hier-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // Root: a real systemd root always has some members, so it is the last
        // line of defence, not the landing point.
        write_fake_cgroup(&root, "1\n2\n", "cpu memory pids\n");
        let unit = root.join("user.slice/user@1000.service");
        write_fake_cgroup(&unit, "", "cpu memory pids\n");
        fs::write(unit.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
        // `app.slice` distributes memory but not cpu: the rule must skip it.
        write_fake_cgroup(&unit.join("app.slice"), "", "memory pids\n");
        let daemon = unit.join("app.slice/scope");
        write_fake_cgroup(&daemon, "4321\n", "");
        let proc_file = root.join("current-cgroup");
        fs::write(
            &proc_file,
            "0::/user.slice/user@1000.service/app.slice/scope\n",
        )
        .unwrap();
        (root, proc_file)
    }

    fn write_fake_cgroup(dir: &Path, procs: &str, subtree_control: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("cgroup.procs"), procs).unwrap();
        fs::write(dir.join("cgroup.subtree_control"), subtree_control).unwrap();
    }

    fn branch_of(ancestor: &Path) -> PathBuf {
        ancestor.join(BRANCH_NAME)
    }

    #[test]
    fn selects_the_nearest_eligible_ancestor() {
        let ancestors = [
            facts("/a", "", "memory pids\n", true),
            facts("/b", "", "cpu memory pids\n", true),
            facts("/c", "", "cpu memory pids\n", true),
        ];
        let selected = select_ancestor(&ancestors).unwrap();
        assert_eq!(selected.path, PathBuf::from("/b"));
    }

    #[test]
    fn skips_ancestors_with_members_or_missing_controllers() {
        let ancestors = [
            facts("/with-procs", "123\n", "cpu memory\n", true),
            facts("/no-cpu", "", "memory pids\n", true),
            facts("/no-memory", "", "cpu pids\n", true),
            facts("/good", "", "+cpu +memory\n", true),
        ];
        let selected = select_ancestor(&ancestors).unwrap();
        assert_eq!(selected.path, PathBuf::from("/good"));
    }

    #[test]
    fn skips_unwritable_ancestors() {
        let ancestors = [
            facts("/read-only", "", "cpu memory\n", false),
            facts("/writable", " \n", "cpu memory\n", true),
        ];
        let selected = select_ancestor(&ancestors).unwrap();
        assert_eq!(selected.path, PathBuf::from("/writable"));
    }

    /// 6.5: when nothing qualifies, the error names every level from nearest to
    /// farthest with its actual reason, including the controllers that *are*
    /// present.
    #[test]
    fn no_ancestor_reports_every_level_and_reason() {
        let ancestors = [
            facts("/nearest", "42\n", "cpu memory\n", true),
            facts("/middle", "", "memory pids\n", true),
            facts("/farthest", "", "cpu memory\n", false),
        ];
        let error = select_ancestor(&ancestors).unwrap_err().to_string();
        assert!(error.contains("no ancestor can host"), "{error}");
        for path in ["/nearest", "/middle", "/farthest"] {
            assert!(error.contains(path), "{path} missing from {error}");
        }
        assert!(error.contains("has member processes"), "{error}");
        assert!(error.contains("missing +cpu"), "{error}");
        assert!(
            error.contains("cgroup.subtree_control lists: memory pids"),
            "{error}"
        );
        assert!(error.contains("not writable by this process"), "{error}");
        // Nearest-first order is part of the contract.
        let nearest = error.find("/nearest").unwrap();
        let middle = error.find("/middle").unwrap();
        let farthest = error.find("/farthest").unwrap();
        assert!(nearest < middle && middle < farthest, "{error}");
    }

    #[test]
    fn empty_ancestor_list_explains_the_root_case() {
        let error = select_ancestor(&[]).unwrap_err().to_string();
        assert!(error.contains("cgroup v2 root"), "{error}");
    }

    #[test]
    fn branch_is_created_under_the_nearest_eligible_ancestor() {
        let (root, proc_file) = fake_hierarchy("branch");
        let daemon = daemon_cgroup_dir(&root, &proc_file).unwrap();
        let branch = ensure_branch_for(&root, &daemon).unwrap();
        let unit = root.join("user.slice/user@1000.service");
        assert_eq!(branch, branch_of(&unit));
        assert!(branch.is_dir());
        let enabled = fs::read_to_string(branch.join("cgroup.subtree_control")).unwrap();
        for controller in BRANCH_CONTROLLERS {
            assert!(
                enabled
                    .split_whitespace()
                    .any(|v| v == format!("+{controller}")),
                "{controller} not enabled in {enabled:?}"
            );
        }
        // Ancestors are read-only: the skipped slice and the root must keep
        // exactly what they had.
        assert_eq!(
            fs::read_to_string(unit.join("app.slice/cgroup.subtree_control")).unwrap(),
            "memory pids\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("cgroup.subtree_control")).unwrap(),
            "cpu memory pids\n"
        );
        assert!(!root.join(BRANCH_NAME).exists(), "never branch at the root");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_enabled_branch_is_reused_without_rewriting() {
        let (root, _proc_file) = fake_hierarchy("reuse");
        let unit = root.join("user.slice/user@1000.service");
        let branch = branch_of(&unit);
        write_fake_cgroup(&branch, "", "cpu memory\n");
        let resolved = ensure_branch(&unit).unwrap();
        assert_eq!(resolved, branch);
        assert_eq!(
            fs::read_to_string(branch.join("cgroup.subtree_control")).unwrap(),
            "cpu memory\n",
            "an already-enabled branch must not be rewritten"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_deleted_branch_is_recreated_before_the_next_leaf() {
        let (root, _proc_file) = fake_hierarchy("recreate");
        let unit = root.join("user.slice/user@1000.service");
        ensure_branch(&unit).unwrap();
        fs::remove_dir_all(branch_of(&unit)).unwrap();
        assert!(!branch_of(&unit).exists());
        let recreated = ensure_branch(&unit).unwrap();
        assert!(recreated.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn branch_with_member_processes_is_refused() {
        let (root, _proc_file) = fake_hierarchy("foreign");
        let unit = root.join("user.slice/user@1000.service");
        let branch = branch_of(&unit);
        write_fake_cgroup(&branch, "777\n", "cpu memory\n");
        let error = ensure_branch(&unit).unwrap_err().to_string();
        assert!(error.contains("member processes"), "{error}");
        assert!(error.contains(&branch.display().to_string()), "{error}");
        fs::remove_dir_all(root).unwrap();
    }

    /// 6.3: the leaf lands under the branch, gets both limits, and never uses
    /// the daemon's own cgroup as its parent.
    #[test]
    fn create_at_places_the_leaf_under_the_branch() {
        let (root, proc_file) = fake_hierarchy("leaf");
        let daemon = daemon_cgroup_dir(&root, &proc_file).unwrap();
        let leaf = Cgroup::create_at(
            &root,
            &proc_file,
            &sandbox(Some(0.5), Some(1024 * 1024)),
            "demo",
        )
        .unwrap();
        let branch = branch_of(&root.join("user.slice/user@1000.service"));
        assert!(
            leaf.path.starts_with(&branch),
            "{} is not under {}",
            leaf.path.display(),
            branch.display()
        );
        assert_ne!(leaf.path.parent().unwrap(), daemon.as_path());
        assert_eq!(
            fs::read_to_string(leaf.path.join("cpu.max")).unwrap(),
            "50000 100000\n"
        );
        assert_eq!(
            fs::read_to_string(leaf.path.join("memory.max")).unwrap(),
            "1048576\n"
        );
        let path = leaf.path.clone();
        drop(PreparedSandbox {
            landlock: None,
            cgroup: Some(leaf),
        });
        assert!(!path.exists(), "an idle leaf must be removed on drop");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_at_without_an_eligible_ancestor_names_the_levels() {
        let root = std::env::temp_dir().join(format!("ak-cgroup-none-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        write_fake_cgroup(&root, "9\n", "memory pids\n");
        let daemon = root.join("scope");
        write_fake_cgroup(&daemon, "1\n", "");
        let proc_file = root.join("current-cgroup");
        fs::write(&proc_file, "0::/scope\n").unwrap();
        let error = Cgroup::create_at(&root, &proc_file, &sandbox(Some(1.0), None), "demo")
            .unwrap_err()
            .to_string();
        assert!(error.contains("no ancestor can host"), "{error}");
        assert!(error.contains("has member processes"), "{error}");
        assert!(error.contains("missing +cpu"), "{error}");
        assert!(!root.join(BRANCH_NAME).exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// 6.3: a program that declares no cpu/mem never reaches the branch rule.
    #[test]
    fn program_without_resource_limits_creates_no_branch() {
        let (root, proc_file) = fake_hierarchy("no-resource");
        let file_only = SandboxSpec {
            cpu: None,
            mem: None,
            file: Some(Vec::new()),
        };
        let prepared =
            PreparedSandbox::prepare_at(&root, &proc_file, Some(&file_only), "demo").unwrap();
        assert!(prepared.test_cgroup_path().is_none());
        assert!(
            !root
                .join("user.slice/user@1000.service")
                .join(BRANCH_NAME)
                .exists()
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// 6.4: the branch is removed only when it is empty.
    #[test]
    fn empty_branch_is_removed_and_non_empty_branches_are_kept() {
        let root = std::env::temp_dir().join(format!("ak-cgroup-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let empty = branch_of(&root);
        write_fake_cgroup(&empty, "", "cpu memory\n");
        remove_empty_branch(&root);
        assert!(!empty.exists(), "an empty branch is removed");

        // A retired leaf (or another daemon's leaf) is a child cgroup.
        let with_leaf = branch_of(&root);
        write_fake_cgroup(&with_leaf, "", "cpu memory\n");
        fs::create_dir_all(with_leaf.join("ak-other-1-2")).unwrap();
        remove_empty_branch(&root);
        assert!(with_leaf.exists(), "a branch with leaves is kept");

        // A branch that still holds member processes is kept too.
        let with_members = branch_of(&root);
        write_fake_cgroup(&with_members, "4242\n", "cpu memory\n");
        remove_empty_branch(&root);
        assert!(with_members.exists(), "a branch with members is kept");
        fs::remove_dir_all(root).unwrap();
    }
}
