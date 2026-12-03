//! Linux kernel restrictions prepared before spawning a managed program.

#![cfg(target_os = "linux")]

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use log::warn;

use crate::config::{FileRuleAccess, SandboxSpec};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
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
        Self::create_at(root, Path::new("/proc/self/cgroup"), spec, name)
    }

    fn create_at(root: &Path, proc_file: &Path, spec: &SandboxSpec, name: &str) -> Result<Self> {
        let relative = current_cgroup(proc_file)?;
        let parent = root.join(relative.strip_prefix("/").unwrap_or(&relative));
        if !parent.is_dir() {
            bail!(
                "sandbox: cgroup: {} is not a cgroup v2 directory",
                parent.display()
            );
        }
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
        let path = parent.join(format!("ak-{safe_name}-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)
            .with_context(|| format!("sandbox: cgroup: cannot create {}", path.display()))?;

        match Self::initialize(&parent, &path, spec) {
            Ok(procs) => Ok(Self { path, procs }),
            Err(error) => {
                if let Err(cleanup) = fs::remove_dir(&path) {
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
/// rmdir, so simulated leaves are removed recursively (tests only).
#[cfg(test)]
fn remove_leaf(path: &Path) -> io::Result<()> {
    fs::remove_dir_all(path)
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
}
