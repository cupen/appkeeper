//! A single supervised program: 7-state machine with startsecs/startretries,
//! restart policies, graceful stop and health marking.

use std::fmt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{debug, error, info, warn};

use crate::config::ResolvedProgram;
#[cfg(unix)]
use crate::config::{GroupSpec, UserSpec};
use crate::platform;
use crate::pump::{self, PumpSet, Stream};

/// How long a foreground program's pump threads get to flush after the child
/// exits (or its pipes close) before `ak dev` moves on.
const DEV_PUMP_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    /// Child process is alive but has not reached `startsecs` yet.
    Starting,
    /// Child process is alive and stable.
    Running,
    /// Graceful stop in progress.
    Stopping,
    /// Waiting for the next restart attempt.
    Backoff,
    /// Exited and will not be restarted (policy or expected exit).
    Exited,
    /// Stopped on request (daemon shutdown or explicit stop).
    Stopped,
    /// Start retries exhausted or `max_restarts` exceeded; no auto restart.
    Fatal,
}

impl fmt::Display for ProgramState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            ProgramState::Starting => "starting",
            ProgramState::Running => "running",
            ProgramState::Stopping => "stopping",
            ProgramState::Backoff => "backoff",
            ProgramState::Exited => "exited",
            ProgramState::Stopped => "stopped",
            ProgramState::Fatal => "fatal",
        };
        f.write_str(s)
    }
}

impl ProgramState {
    /// May an app/program in this state be removed (guard-remove-until-stopped
    /// D2)? `running`, `starting` and `stopping` mean a live child or a stop
    /// that has not converged; `backoff` means an automatic restart is already
    /// scheduled. All four block removal — `backoff` is deliberately NOT
    /// exempt, or the removed definition could be resurrected mid-removal.
    /// `stopped`, `exited` and `fatal` allow removal regardless of whether the
    /// user ever ran an explicit stop.
    ///
    /// This is the single predicate shared by the Supervisor `Remove` command
    /// and the apply deletion precheck; no entry point may re-implement it.
    pub fn removable(self) -> bool {
        !matches!(
            self,
            ProgramState::Running
                | ProgramState::Starting
                | ProgramState::Stopping
                | ProgramState::Backoff
        )
    }
}

/// How a managed child is attached to its surroundings (design D5 of
/// `add-foreground-run`; `DevCaptured` added by `dev-webui-program-logs` D2).
/// The daemon keeps the historical shape; `ak dev` picks the foreground
/// shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpawnMode {
    /// Daemon (default): own process group, stdin from `/dev/null`, stdout and
    /// stderr piped into the log pump (ring + file sink); `stop` signals the
    /// whole group.
    #[default]
    Daemon,
    /// Foreground single program without the console: inherit `ak dev`'s
    /// stdio (so the child stays in the terminal's foreground process group
    /// and keeps TTY semantics), and stop by signalling the child's pid — its
    /// pid is NOT a process group id in this mode.
    DevDirect,
    /// Foreground single program with the console on: stdout/stderr piped
    /// into the pump (memory ring + raw terminal echo), stdin still inherited;
    /// stays in `ak dev`'s process group and stops by pid.
    DevCaptured,
    /// Foreground multi program: own process group, stdout/stderr piped into
    /// the pump (memory ring + prefixed terminal echo); `stop` signals the
    /// group.
    DevPrefixed,
}

impl SpawnMode {
    /// Does the child live in its own process group? True for the daemon and
    /// the prefixed foreground shape; false for the direct/captured ones,
    /// which must stay in the terminal's foreground group so Ctrl+C reaches
    /// them and TTY detection keeps its semantics.
    pub fn own_process_group(self) -> bool {
        matches!(self, SpawnMode::Daemon | SpawnMode::DevPrefixed)
    }

    /// Must `stop` signal the pid alone instead of its process group?
    pub fn stops_by_pid(self) -> bool {
        matches!(self, SpawnMode::DevDirect | SpawnMode::DevCaptured)
    }
}

/// The last observed child outcome, for exit-code summarization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitOutcome {
    /// No child has exited yet, or the last attempt produced no child.
    None,
    /// The child exited normally with this code.
    Code(i32),
    /// The child was terminated by this signal (unix).
    Signalled(i32),
}

pub struct ManagedProgram {
    pub def: ResolvedProgram,
    pub log_dir: PathBuf,
    /// Attachment shape; `Daemon` unless a foreground runner sets it.
    mode: SpawnMode,
    out_ring: Arc<pump::Ring>,
    err_ring: Arc<pump::Ring>,
    /// Effective in-memory log buffer budget fixed at construction time
    /// (out+err shared); a config reload never resizes an existing buffer.
    log_buffer_bytes: u64,
    state: ProgramState,
    child: Option<Child>,
    job: Option<platform::JobHandle>,
    start_time: Option<Instant>,
    restart_at: Option<Instant>,
    start_failures: u32,
    restarts_done: u32,
    total_exits: u64,
    health_fails: u32,
    unhealthy: bool,
    /// Monotonic count of trips into the `unhealthy` state. The flag itself
    /// is transient — `stop()` / an observed exit clear it, and the dev
    /// renderer cannot sample it while the engine holds the state lock across
    /// a blocking stop (add-dev-webui D5). The presentation layer diffs this
    /// counter instead, so no terminal line is invented from a guess. The
    /// daemon never reads it.
    health_trips: u32,
    /// Monotonic count of `restart_on_unhealthy` restart requests raised by
    /// [`ManagedProgram::record_health`]. Same rationale as
    /// [`Self::health_trips`]; the dev renderer prints
    /// `restarting (unhealthy)` on a diff.
    health_restarts: u32,
    /// True once the program's health has been positively confirmed: for a
    /// program without a health check this is set at spawn time; for one with
    /// a health check it is set by the first successful probe
    /// (run-daemon-first D6 — `unhealthy: false` alone cannot distinguish
    /// "not probed yet" from "probed and healthy").
    health_confirmed: bool,
    /// Set by an explicit stop; cleared on the next start. A user-stopped
    /// program must not be auto-started again by dependency evaluation.
    user_stopped: bool,
    last_exit: Option<String>,
    /// Numeric exit code of the last child, taken from `status.code()`.
    /// The Display string is locale/toolchain-dependent ("exit code" vs
    /// "exit status"), so restart decisions must not parse it.
    last_code: Option<i32>,
    /// Signal number when the last child was killed instead of exiting
    /// (unix only; always `None` on Windows).
    last_signal: Option<i32>,
    /// How long the last observed child ran, in seconds (control-plane spec:
    /// 退出信息结构化).
    last_duration_secs: Option<f64>,
    /// Why the last run attempt produced no child (sandbox preparation or
    /// spawn failure); cleared by the next observed exit.
    last_error: Option<String>,
    fatal_reason: Option<String>,
    pumps: Option<PumpSet>,
    /// The restrictions prepared for the current child. Held for the whole
    /// child lifetime so the cgroup leaf is not removed while in use; the
    /// `pre_exec` closures only borrow a clone of the same handle.
    #[cfg(target_os = "linux")]
    sandbox: Option<Arc<crate::sandbox::PreparedSandbox>>,
}

/// The identity switch a child needs before exec. `None`-valued `groups`
/// means "do not touch supplementary groups" (a non-root group-only switch).
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpawnIdentity {
    run_uid: u32,
    effective_gid: u32,
    /// Supplementary groups to install (root path only); `None` = leave as-is.
    groups: Option<Vec<u32>>,
    set_uid: bool,
    set_gid: bool,
    umask: Option<u32>,
}

/// Decide the pre-exec identity switch (process-management spec: 子进程运行身份).
/// Pure so it can be unit-tested without spawning; feasibility (non-root
/// cross-user, group membership) is enforced upstream in the daemon.
#[cfg(unix)]
fn spawn_identity(
    user: Option<&UserSpec>,
    group: Option<&GroupSpec>,
    umask: Option<u32>,
    euid: u32,
    egid: u32,
) -> Option<SpawnIdentity> {
    let run_uid = user.map(|u| u.uid).unwrap_or(euid);
    let effective_gid = group
        .map(|g| g.gid)
        .or_else(|| user.map(|u| u.gid))
        .unwrap_or(egid);
    let set_uid = run_uid != euid;
    let set_gid = effective_gid != egid;
    if !set_uid && !set_gid && umask.is_none() {
        return None;
    }
    // Only root can reset supplementary groups; a non-root same-user group
    // switch is limited to `setgid` (the daemon must already belong to it).
    let groups = if euid == 0 && set_uid {
        let mut groups = user.map(|u| u.groups.clone()).unwrap_or_default();
        if !groups.contains(&effective_gid) {
            groups.push(effective_gid);
        }
        Some(groups)
    } else {
        None
    };
    Some(SpawnIdentity {
        run_uid,
        effective_gid,
        groups,
        set_uid,
        set_gid,
        umask,
    })
}

/// The terminating signal of an exited child, if any (control-plane spec:
/// 退出信息结构化). `ExitStatus::code()` is `None` in exactly that case.
fn exit_signal(status: std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

impl ManagedProgram {
    pub fn new(def: ResolvedProgram, log_dir: PathBuf, log_buffer_bytes: u64) -> Self {
        let (out_ring, err_ring) = pump::Ring::pair(log_buffer_bytes);
        Self {
            def,
            log_dir,
            mode: SpawnMode::Daemon,
            out_ring,
            err_ring,
            log_buffer_bytes,
            state: ProgramState::Stopped,
            child: None,
            job: None,
            start_time: None,
            restart_at: None,
            start_failures: 0,
            restarts_done: 0,
            total_exits: 0,
            health_fails: 0,
            unhealthy: false,
            health_trips: 0,
            health_restarts: 0,
            health_confirmed: false,
            user_stopped: false,
            last_exit: None,
            last_code: None,
            last_signal: None,
            last_duration_secs: None,
            last_error: None,
            fatal_reason: None,
            pumps: None,
            #[cfg(target_os = "linux")]
            sandbox: None,
        }
    }

    #[allow(dead_code)]
    pub fn name(&self) -> &str {
        &self.def.name
    }

    /// Select the attachment shape (default: [`SpawnMode::Daemon`]). The
    /// daemon never calls this, so its behavior is unchanged.
    pub fn with_spawn_mode(mut self, mode: SpawnMode) -> Self {
        self.mode = mode;
        self
    }

    /// The attachment shape this program was built with (test accessor).
    #[cfg(test)]
    pub fn spawn_mode(&self) -> SpawnMode {
        self.mode
    }

    /// The last observed child outcome: `None` before any exit (and after a
    /// failed spawn), otherwise the exit code or terminating signal.
    pub fn last_outcome(&self) -> ExitOutcome {
        if self.last_error.is_some() {
            return ExitOutcome::None;
        }
        match (self.last_code, self.last_signal) {
            (Some(code), _) => ExitOutcome::Code(code),
            (None, Some(sig)) => ExitOutcome::Signalled(sig),
            (None, None) => ExitOutcome::None,
        }
    }

    pub fn state(&self) -> ProgramState {
        self.state
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, ProgramState::Running | ProgramState::Starting) && self.child.is_some()
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }

    pub fn unhealthy(&self) -> bool {
        self.unhealthy
    }

    /// How many times this program has entered the `unhealthy` state
    /// (monotonic). The dev terminal renderer diffs it to print the
    /// `unhealthy` line (add-dev-webui D5).
    pub fn health_trips(&self) -> u32 {
        self.health_trips
    }

    /// How many `restart_on_unhealthy` restart requests this program raised
    /// (monotonic). The dev terminal renderer diffs it to print
    /// `restarting (unhealthy)` (add-dev-webui D5).
    pub fn health_restarts(&self) -> u32 {
        self.health_restarts
    }

    /// Has the program's health been positively confirmed? A program without
    /// a health check is confirmed as soon as it spawns (nothing to wait on);
    /// one with a check is confirmed by its first successful probe
    /// (run-daemon-first D6).
    pub fn health_confirmed(&self) -> bool {
        self.health_confirmed
    }

    /// True when an explicit user stop requested this program to stay down.
    pub fn user_stopped(&self) -> bool {
        self.user_stopped
    }

    pub fn total_exits(&self) -> u64 {
        self.total_exits
    }

    pub fn last_exit(&self) -> Option<&str> {
        self.last_exit.as_deref()
    }

    /// Structured exit information (control-plane spec: 退出信息结构化):
    /// exactly one of code/signal is `Some` after an observed exit; all three
    /// are `None` before the first exit and after a run attempt that produced
    /// no child (`last_exit_error` is set instead). `last_code` itself keeps
    /// its meaning for restart decisions.
    pub fn last_exit_code(&self) -> Option<i32> {
        if self.last_error.is_some() {
            None
        } else {
            self.last_code
        }
    }

    pub fn last_exit_signal(&self) -> Option<i32> {
        if self.last_error.is_some() {
            None
        } else {
            self.last_signal
        }
    }

    /// Duration of the last observed run in seconds (never for a failed start).
    pub fn last_exit_duration_secs(&self) -> Option<f64> {
        if self.last_error.is_some() {
            None
        } else {
            self.last_duration_secs
        }
    }

    /// Why the last run attempt produced no child, if that is the case.
    pub fn last_exit_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn fatal_reason(&self) -> Option<&str> {
        self.fatal_reason.as_deref()
    }

    pub fn wait_reason(&self) -> Option<String> {
        if !self.def.depends_on.is_empty()
            && self.state == ProgramState::Stopped
            && !self.user_stopped
        {
            Some(format!(
                "waiting for dependencies: {}",
                self.def.depends_on.join(", ")
            ))
        } else {
            None
        }
    }

    /// Access the ring buffer of a stream (for the log API). The rings live
    /// as long as the program, so tails survive exits and restarts.
    pub fn ring(&self, stream: Stream) -> Arc<pump::Ring> {
        match stream {
            Stream::Out => self.out_ring.clone(),
            Stream::Err => self.err_ring.clone(),
        }
    }

    /// The effective in-memory log buffer budget (bytes, out+err shared)
    /// this program was constructed with; projected as `log_buffer_bytes`.
    pub fn log_buffer_bytes(&self) -> u64 {
        self.log_buffer_bytes
    }

    /// Current per-stream log line rates for the status projection.
    pub fn log_rates(&self) -> crate::metrics::LogRates {
        crate::metrics::LogRates {
            out: crate::metrics::StreamRate::of(self.out_ring.rate()),
            err: crate::metrics::StreamRate::of(self.err_ring.rate()),
        }
    }

    fn backoff_delay(&self, attempt: u32) -> f64 {
        (self.def.restart_backoff * 2f64.powi(attempt as i32)).min(self.def.max_restart_backoff)
    }

    /// Start the child process. On failure the normal backoff/fatal logic applies.
    pub fn spawn(&mut self) {
        self.user_stopped = false;
        self.cleanup_sandbox();
        let name = self.def.name.clone();
        let mut cmd = Command::new(&self.def.command);
        cmd.args(&self.def.args).envs(&self.def.env);
        match self.mode {
            SpawnMode::DevDirect => {
                // Foreground single program without the console: the child
                // shares ak dev's terminal (stdin/stdout/stderr and its
                // foreground process group), keeping TTY semantics.
                cmd.stdin(Stdio::inherit())
                    .stdout(Stdio::inherit())
                    .stderr(Stdio::inherit());
            }
            SpawnMode::DevCaptured => {
                // Foreground single program with the console: stdout/stderr
                // are captured for the console and echoed raw; stdin still
                // inherits the terminal.
                cmd.stdin(Stdio::inherit())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
            }
            SpawnMode::Daemon | SpawnMode::DevPrefixed => {
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
            }
        }
        if !self.def.work_dir.as_os_str().is_empty() {
            cmd.current_dir(&self.def.work_dir);
        }
        // Identity environment: only fill in keys the config did not set
        // explicitly (configuration spec: 未显式设置时注入 passwd 值).
        if let Some(user) = &self.def.user {
            let values = [
                ("HOME", user.home.to_string_lossy().into_owned()),
                ("USER", user.name.clone()),
                ("LOGNAME", user.name.clone()),
                ("SHELL", user.shell.to_string_lossy().into_owned()),
            ];
            for (key, value) in values {
                if !self.def.env.contains_key(key) {
                    cmd.env(key, value);
                }
            }
        }
        #[cfg(target_os = "linux")]
        let prepared = match crate::sandbox::PreparedSandbox::prepare(
            self.def.sandbox.as_ref(),
            &self.def.name,
        ) {
            Ok(prepared) => prepared,
            Err(e) => {
                error!("program[{name}] failed to prepare sandbox: {e:#}");
                let message = format!("sandbox error: {e:#}");
                self.last_exit = Some(message.clone());
                self.last_error = Some(message);
                self.total_exits += 1;
                self.handle_failed_start(Instant::now());
                return;
            }
        };
        #[cfg(target_os = "linux")]
        let prepared = Arc::new(prepared);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;

            // Own process group so we can kill the whole tree later. The
            // direct foreground shape deliberately stays in the terminal's
            // foreground group (killing by group would then be wrong).
            if self.mode.own_process_group() {
                cmd.process_group(0);
            }

            // SAFETY: plain getters.
            let euid = unsafe { libc::geteuid() };
            let egid = unsafe { libc::getegid() };
            let id = spawn_identity(
                self.def.user.as_ref(),
                self.def.group.as_ref(),
                self.def.umask,
                euid,
                egid,
            );
            let gids: Option<Vec<libc::gid_t>> = id
                .as_ref()
                .and_then(|id| id.groups.as_ref())
                .map(|groups| groups.iter().map(|g| *g as libc::gid_t).collect());
            let uid = id
                .as_ref()
                .map(|id| id.run_uid as libc::uid_t)
                .unwrap_or(euid);
            let gid = id
                .as_ref()
                .map(|id| id.effective_gid as libc::gid_t)
                .unwrap_or(egid);
            let set_uid = id.as_ref().map(|id| id.set_uid).unwrap_or(false);
            let set_gid = id.as_ref().map(|id| id.set_gid).unwrap_or(false);
            let mask = id.and_then(|id| id.umask);

            #[cfg(target_os = "linux")]
            if prepared.is_active() {
                let cgroup = Arc::clone(&prepared);
                // Join while the child still has the daemon's cgroup credentials.
                unsafe {
                    cmd.pre_exec(move || cgroup.join_cgroup_pre_exec());
                }
            }
            // The closure gets its own handle so the local one survives for
            // the success/error bookkeeping below.
            #[cfg(target_os = "linux")]
            let landlock = Arc::clone(&prepared);
            // SAFETY: the hook only invokes raw syscalls and prepared, owned data.
            unsafe {
                cmd.pre_exec(move || {
                    if let Some(gids) = &gids
                        && libc::setgroups(gids.len(), gids.as_ptr()) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    if set_gid && libc::setgid(gid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if set_uid && libc::setuid(uid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if let Some(mask) = mask {
                        libc::umask(mask as libc::mode_t);
                    }
                    #[cfg(target_os = "linux")]
                    landlock.apply_landlock_pre_exec()?;
                    Ok(())
                });
            }
        }
        // The spawn plan at debug level: enough to verify argument/identity
        // resolution without ever leaking `def.env` values (they may hold
        // tokens).
        debug!(
            "program[{name}] spawn plan: command={} args={:?} work_dir={} user={:?} group={:?}",
            self.def.command,
            self.def.args,
            self.def.work_dir.display(),
            self.def.user.as_ref().map(|u| u.name.as_str()),
            self.def.group.as_ref().map(|g| g.name.as_str()),
        );
        match cmd.spawn() {
            Ok(mut child) => {
                // Keep the prepared restrictions alive for exactly this
                // child; dropping them earlier would remove a cgroup that
                // still has running members (the pre_exec clones are dropped
                // when `cmd` goes out of scope).
                #[cfg(target_os = "linux")]
                {
                    self.sandbox = prepared.is_active().then(|| Arc::clone(&prepared));
                }
                let pid = child.id();
                self.job = platform::JobHandle::attach(&child);
                // New process: the previous one's log rates must not carry over.
                self.out_ring.reset_rate();
                self.err_ring.reset_rate();
                match self.mode {
                    SpawnMode::Daemon => {
                        let out = child.stdout.take().expect("stdout was piped");
                        let err = child.stderr.take().expect("stderr was piped");
                        self.pumps = Some(pump::start(
                            out,
                            err,
                            &name,
                            self.out_ring.clone(),
                            self.err_ring.clone(),
                            pump::FileSink::Disk {
                                log_dir: self.log_dir.clone(),
                                max_size: self.def.log_max_size,
                                keep: self.def.log_rotate_keep,
                            },
                            pump::EchoMode::None,
                        ));
                    }
                    SpawnMode::DevCaptured => {
                        // Dev single program with the console on: pipe into the
                        // pump (memory ring + raw terminal echo), never a file.
                        let out = child.stdout.take().expect("stdout was piped");
                        let err = child.stderr.take().expect("stderr was piped");
                        self.pumps = Some(pump::start(
                            out,
                            err,
                            &name,
                            self.out_ring.clone(),
                            self.err_ring.clone(),
                            pump::FileSink::None,
                            pump::EchoMode::Raw,
                        ));
                    }
                    SpawnMode::DevPrefixed => {
                        // Dev multi program: pipe into the pump (memory ring +
                        // `[<name>] ` prefixed terminal echo), never a file.
                        let out = child.stdout.take().expect("stdout was piped");
                        let err = child.stderr.take().expect("stderr was piped");
                        self.pumps = Some(pump::start(
                            out,
                            err,
                            &name,
                            self.out_ring.clone(),
                            self.err_ring.clone(),
                            pump::FileSink::None,
                            pump::EchoMode::Prefixed(name.clone()),
                        ));
                    }
                    SpawnMode::DevDirect => {
                        // Inherited stdio: nothing to drain or forward.
                    }
                }
                self.child = Some(child);
                self.start_time = Some(Instant::now());
                self.state = ProgramState::Starting;
                // No health check → nothing to confirm; a checked program
                // stays unconfirmed until its first successful probe.
                self.health_confirmed = self.def.health.is_none();
                info!("program[{name}] starting (pid {pid})");
            }
            Err(e) => {
                error!(
                    "program[{name}] failed to start {:?}: {e}",
                    self.def.command
                );
                // `pre_exec` may only return a raw errno; any hook in it can
                // be the failure (identity switch as well as sandbox setup),
                // so the context stays neutral instead of claiming the
                // restrictions were applied.
                #[cfg(target_os = "linux")]
                let message = if prepared.is_active() {
                    format!("spawn error: {e} (sandbox: setup runs in pre_exec)")
                } else {
                    format!("spawn error: {e}")
                };
                #[cfg(not(target_os = "linux"))]
                let message = format!("spawn error: {e}");
                self.last_exit = Some(message.clone());
                self.last_error = Some(message);
                self.total_exits += 1;
                self.handle_failed_start(Instant::now());
            }
        }
    }

    /// One monitoring step; called from the supervisor loop.
    pub fn tick(&mut self, now: Instant) {
        match self.state {
            ProgramState::Starting => {
                // `startsecs = 0.0` means "spawned is started": promote before
                // observing an exit so a one-shot that is already gone is a
                // normal exit, not a start failure. This holds for every host —
                // a daemon-supervised one-shot has the same meaning. Positive
                // `startsecs` keeps the daemon's historical exit-first ordering
                // (dying inside the window is a failed start), while `ak dev`
                // promotes as soon as the window elapses.
                let stable = self
                    .start_time
                    .map(|t| t.elapsed() >= Duration::from_secs_f64(self.def.startsecs))
                    .unwrap_or(false);
                let promote_first = self.mode != SpawnMode::Daemon || self.def.startsecs <= 0.0;
                if stable && promote_first {
                    self.state = ProgramState::Running;
                    self.start_failures = 0;
                    self.unhealthy = false;
                    self.tick(now);
                    return;
                }
                // Did it die before reaching startsecs?
                let exited = match self.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => Some(status),
                        Ok(None) => None,
                        Err(e) => {
                            warn!("program[{}] try_wait failed: {e}", self.def.name);
                            None
                        }
                    },
                    None => None,
                };
                if let Some(status) = exited {
                    let uptime = self.start_time.map(|t| t.elapsed()).unwrap_or_default();
                    self.finish_child(status);
                    self.total_exits += 1;
                    self.last_code = status.code();
                    self.last_signal = exit_signal(status);
                    self.last_duration_secs = Some(uptime.as_secs_f64());
                    self.last_error = None;
                    self.last_exit = Some(format!("{status} after {:.1}s", uptime.as_secs_f64()));
                    self.handle_failed_start(now);
                } else if self
                    .start_time
                    .map(|t| t.elapsed() >= Duration::from_secs_f64(self.def.startsecs))
                    .unwrap_or(false)
                {
                    // Stable run: the start-retry budget resets.
                    self.state = ProgramState::Running;
                    self.start_failures = 0;
                    self.unhealthy = false;
                    debug!(
                        "program[{}] is now running (stable for {:.1}s)",
                        self.def.name, self.def.startsecs
                    );
                }
            }
            ProgramState::Running => {
                let status = match self.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => Some(status),
                        Ok(None) => None,
                        Err(e) => {
                            warn!("program[{}] try_wait failed: {e}", self.def.name);
                            None
                        }
                    },
                    None => None,
                };
                if let Some(status) = status {
                    self.finish_child(status);
                    self.total_exits += 1;
                    self.last_code = status.code();
                    self.last_signal = exit_signal(status);
                    let uptime = self.start_time.map(|t| t.elapsed()).unwrap_or_default();
                    self.last_duration_secs = Some(uptime.as_secs_f64());
                    self.last_error = None;
                    self.last_exit = Some(format!("{status} after {:.1}s", uptime.as_secs_f64()));
                    info!(
                        "program[{}] exited: {} (exit #{})",
                        self.def.name,
                        self.last_exit.as_deref().unwrap_or_default(),
                        self.total_exits
                    );
                    if uptime >= Duration::from_secs_f64(self.def.backoff_reset_after.max(0.0)) {
                        debug!(
                            "program[{}] ran stable for {:.1}s, resetting restart counter",
                            self.def.name,
                            uptime.as_secs_f64()
                        );
                        self.restarts_done = 0;
                    }
                    self.schedule_after_exit(now);
                }
            }
            ProgramState::Backoff => {
                if matches!(self.restart_at, Some(t) if now >= t) {
                    self.spawn();
                }
            }
            _ => {}
        }
    }

    fn finish_child(&mut self, status: std::process::ExitStatus) {
        self.child = None;
        // Dropping the job handle lets the kernel clean up leftovers (Windows);
        // pumps finish on EOF.
        self.job = None;
        // Foreground dev shapes wait briefly for the pump threads to reach
        // EOF so the child's last output is echoed/ringed before `ak dev`
        // exits (or before a restart's new pipes start). Bounded: a leaked
        // grandchild holding the pipe cannot hang the run; the daemon keeps
        // detaching immediately as before.
        self.drain_pumps();
        self.unhealthy = false;
        self.health_fails = 0;
        // The dead process's confirmation is stale; the next spawn re-derives
        // it (no-health programs confirm immediately).
        self.health_confirmed = false;
        self.cleanup_sandbox();
        let _ = status;
    }

    fn handle_failed_start(&mut self, now: Instant) {
        self.start_failures += 1;
        if self.start_failures > self.def.startretries {
            self.state = ProgramState::Fatal;
            self.fatal_reason = Some(format!(
                "start failed {} times (budget {})",
                self.start_failures, self.def.startretries
            ));
            error!(
                "program[{}] entering FATAL state: {}",
                self.def.name,
                self.fatal_reason.as_deref().unwrap_or_default()
            );
            return;
        }
        let delay = self.backoff_delay(self.start_failures.saturating_sub(1));
        self.restart_at = Some(now + Duration::from_secs_f64(delay));
        self.state = ProgramState::Backoff;
        warn!(
            "program[{}] start failed ({}/{}), retrying in {:.1}s",
            self.def.name, self.start_failures, self.def.startretries, delay
        );
    }

    fn schedule_after_exit(&mut self, now: Instant) {
        // Four `restart` strategies (process-management spec): `no` never
        // restarts; `on-failure` restarts when the exit code is not in the
        // expected list; `always`/`unless-stopped` restart on any exit
        // (unless-stopped behaves like always within a daemon session).
        let restart = self
            .def
            .restart
            .restarts_on_exit(self.last_code, &self.def.exit_codes);
        if !restart {
            self.state = ProgramState::Exited;
            info!(
                "program[{}] not restarted (restart = {})",
                self.def.name, self.def.restart
            );
            return;
        }
        if self.def.max_restarts > 0 && self.restarts_done >= self.def.max_restarts {
            self.state = ProgramState::Fatal;
            self.fatal_reason = Some(format!("exceeded max_restarts ({})", self.def.max_restarts));
            error!(
                "program[{}] entering FATAL state: {}",
                self.def.name,
                self.fatal_reason.as_deref().unwrap_or_default()
            );
            return;
        }
        let delay = self.backoff_delay(self.restarts_done);
        self.restart_at = Some(now + Duration::from_secs_f64(delay));
        self.restarts_done += 1;
        self.state = ProgramState::Backoff;
        warn!(
            "program[{}] will restart in {:.1}s (restart #{})",
            self.def.name, delay, self.restarts_done
        );
    }

    /// Stop the child (if any) and wait for it to die.
    pub fn stop(&mut self) {
        self.user_stopped = true;
        self.restart_at = None;
        let Some(mut child) = self.child.take() else {
            if matches!(self.state, ProgramState::Backoff) {
                self.state = ProgramState::Stopped;
            }
            // A stop request always releases this run's sandbox, even if the
            // child is already gone (backoff after a failed start).
            self.cleanup_sandbox();
            return;
        };
        let pid = child.id();
        self.state = ProgramState::Stopping;
        info!("program[{}] stopping (pid {pid})...", self.def.name);

        #[cfg(unix)]
        {
            // The direct foreground shape's child is NOT a process group
            // leader (it stays in the terminal's foreground group), so the
            // graceful request must target its pid. killpg would fail there
            // and silently degrade the stop into an immediate SIGKILL.
            let signalled = if self.mode.stops_by_pid() {
                platform::send_signal(pid, platform::Signal::Term).is_ok()
            } else {
                platform::terminate_gracefully(pid)
            };
            if signalled {
                let deadline =
                    Instant::now() + Duration::from_secs_f64(self.def.stop_timeout.max(0.0));
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() >= deadline => break,
                        Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                        Err(_) => break,
                    }
                }
            }
        }

        // Last resort (and the only option on Windows): hard kill the tree.
        // A direct foreground child has no group of its own; killing the pid
        // is exactly like running the program directly in a terminal.
        #[cfg(unix)]
        if self.mode.own_process_group() {
            let _ = platform::kill_group(pid);
        }
        let _ = child.kill();
        let _ = child.wait();
        self.job = None;
        self.drain_pumps();
        self.unhealthy = false;
        self.health_confirmed = false;
        self.cleanup_sandbox();
        self.state = ProgramState::Stopped;
        info!("program[{}] stopped", self.def.name);
    }

    /// Drop the pump set, giving foreground dev shapes a bounded chance to
    /// flush the last output into the ring/terminal first (the same rule as
    /// `finish_child`; the daemon keeps detaching immediately).
    fn drain_pumps(&mut self) {
        if let Some(mut pumps) = self.pumps.take()
            && self.mode != SpawnMode::Daemon
        {
            pumps.drain_for(DEV_PUMP_DRAIN_TIMEOUT);
        }
    }

    /// Drop the sandbox handle of the finished run. The `Drop` impl of
    /// `PreparedSandbox` performs the actual (single) cleanup; taking the
    /// option first makes repeated calls no-ops instead of double cleanup.
    fn cleanup_sandbox(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.sandbox = None;
        }
    }

    /// Record a health probe result. Returns true if this should trigger a
    /// restart (unhealthy + restart_on_unhealthy).
    pub fn record_health(&mut self, healthy: bool, _now: Instant) -> bool {
        match healthy {
            true => {
                self.health_fails = 0;
                // First successful probe confirms health (run-daemon-first D6);
                // the startup judgement waits on `Running && health_confirmed`.
                self.health_confirmed = true;
                if self.unhealthy {
                    self.unhealthy = false;
                    info!("program[{}] is healthy again", self.def.name);
                }
                false
            }
            false => {
                // Failures during the warm-up window do not count.
                let warming = self
                    .start_time
                    .map(|t| t.elapsed() < Duration::from_secs_f64(self.def.startsecs + 0.0))
                    .unwrap_or(false)
                    || self.state != ProgramState::Running;
                if warming {
                    return false;
                }
                self.health_fails += 1;
                if self.health_fails < self.def.health.as_ref().map(|h| h.retries).unwrap_or(1) {
                    return false;
                }
                self.health_fails = 0;
                if !self.unhealthy {
                    self.unhealthy = true;
                    self.health_trips = self.health_trips.saturating_add(1);
                    warn!("program[{}] is UNHEALTHY", self.def.name);
                }
                let restart = self.def.restart_on_unhealthy && self.state == ProgramState::Running;
                if restart {
                    self.health_restarts = self.health_restarts.saturating_add(1);
                }
                restart
            }
        }
    }

    /// Clear a fatal state after an explicit start request.
    pub fn clear_fatal(&mut self) {
        self.fatal_reason = None;
        self.start_failures = 0;
        self.restarts_done = 0;
    }

    /// Enter fatal because a dependency is permanently unavailable.
    pub fn mark_dependency_fatal(&mut self, reason: String) {
        if self.state != ProgramState::Stopped {
            return;
        }
        self.state = ProgramState::Fatal;
        self.fatal_reason = Some(format!("dependencies unavailable: {reason}"));
        error!(
            "program[{}] entering FATAL state: {}",
            self.def.name,
            self.fatal_reason.as_deref().unwrap_or_default()
        );
    }

    /// Uptime of the current (or last) run, for status display.
    pub fn uptime_secs(&self) -> f64 {
        self.start_time
            .filter(|_| self.is_running())
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::thread;

    use crate::config::{AppRaw, FileRule, FileRuleAccess, SandboxSpec, resolve_app};

    fn resolved(toml_text: &str) -> ResolvedProgram {
        let raw: AppRaw = toml::from_str(toml_text).unwrap();
        let app = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        app.programs.into_iter().next().unwrap()
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ak-test-prog-{}-{}", tag, std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn make(toml_text: &str, tag: &str) -> ManagedProgram {
        let def = resolved(toml_text);
        ManagedProgram::new(def, tmp_dir(tag), 100)
    }

    /// 2.3/1.2: the constructor fixes the effective byte budget on the shared
    /// out/err buffer (both handles see the same budget).
    #[test]
    fn constructor_uses_the_effective_log_buffer_budget() {
        let def = resolved("[program.t]\ncommand = 'x'\n");
        let p = ManagedProgram::new(def, tmp_dir("budget"), 1234);
        assert_eq!(p.log_buffer_bytes(), 1234);
        let out = p.ring(Stream::Out);
        let err = p.ring(Stream::Err);
        out.push("x".repeat(2000));
        assert_eq!(out.tail(10), vec!["x".repeat(1234)]);
        assert!(err.tail(10).is_empty(), "the err handle shares the buffer");
    }

    fn fast_exit(overrides: &str) -> String {
        format!(
            // TOML literal string ('') so the inner double quotes need no escaping
            "[program.t]\ncommand = '{}'\nstartsecs = 0.05\nrestart_backoff = 0.05\nmax_restart_backoff = 0.05\nbackoff_reset_after = 3600\n{}",
            if cfg!(windows) {
                "cmd /c exit 3"
            } else {
                "sh -c \"exit 3\""
            },
            overrides
        )
    }

    /// A program that lives ~1s and then exits 0, long enough to pass
    /// `startsecs` and become Running.
    fn slow_exit(overrides: &str) -> String {
        format!(
            "[program.t]\ncommand = \"{}\"\nstartsecs = 0.2\nrestart_backoff = 0.05\nmax_restart_backoff = 0.05\nbackoff_reset_after = 3600\n{}",
            if cfg!(windows) {
                "ping -n 2 127.0.0.1"
            } else {
                "sleep 1"
            },
            overrides
        )
    }

    fn drive(p: &mut ManagedProgram, until: impl Fn(&ManagedProgram) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !until(p) {
            p.tick(Instant::now());
            thread::sleep(Duration::from_millis(10));
        }
        p.tick(Instant::now());
    }

    #[cfg(target_os = "linux")]
    fn toml_path(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    }

    #[cfg(target_os = "linux")]
    fn sandbox_shell(work_dir: &Path, body: &str, rules: &str) -> ManagedProgram {
        let script = work_dir.join("sandbox-script.sh");
        std::fs::write(&script, body).unwrap();
        let config = format!(
            "[program.t]\ncommand = \"/bin/sh\"\nargs = [\"{}\"]\nstartretries = 0\nrestart = \"no\"\nstartsecs = 0.0\n\nsandbox = {{ file = [{rules}] }}\n",
            toml_path(&script)
        );
        make(&config, "sandbox-kernel")
    }

    #[cfg(target_os = "linux")]
    fn sandbox_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let root = tmp_dir(&format!("sandbox-{tag}"));
        let work_dir = root.join("work");
        let read = root.join("read");
        let data = root.join("read/data");
        for dir in [&work_dir, &read, &data] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(read.join("input"), "read").unwrap();
        (root, work_dir, read, data)
    }

    #[cfg(target_os = "linux")]
    fn sandbox_file_rules(work_dir: &Path, read: &Path, data: &Path) -> String {
        let mut dirs = vec!["/usr".to_owned(), "/etc".to_owned()];
        dirs.push(toml_path(work_dir));
        dirs.push(toml_path(read));
        let rules = dirs
            .into_iter()
            .map(|p| format!("\"{p}:r\""))
            .collect::<Vec<_>>();
        format!("{}, \"{}:rw\"", rules.join(", "), toml_path(data))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_allows_read_write_truncation_and_logs() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let (root, work, read, data) = sandbox_roots("rw");
        let rules = sandbox_file_rules(&work, &read, &data);
        let input = toml_path(&read.join("input"));
        let output = toml_path(&data.join("output"));
        let body = format!(
            "cat '{input}'\nprintf logs >&2\n: > '{output}'\nprintf rw > '{output}'\ncat '{output}'\n"
        );
        let mut p = sandbox_shell(&work, &body, &rules);
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert_eq!(std::fs::read_to_string(data.join("output")).unwrap(), "rw");
        let log = std::fs::read_to_string(p.log_dir.join("t.out.log")).unwrap();
        assert!(log.contains("read") && log.contains("rw"), "{log}");
        assert!(
            std::fs::read_to_string(p.log_dir.join("t.err.log"))
                .unwrap()
                .contains("logs")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_nested_write_overrides_read_only_parent_and_blocks_truncate() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let (root, work, read, data) = sandbox_roots("nested");
        std::fs::write(read.join("readonly"), "keep").unwrap();
        let rules = format!(
            "\"/usr:r\", \"/etc:r\", \"{}:r\", \"{}:rw\", \"{}:r\"",
            toml_path(&read),
            toml_path(&data),
            toml_path(&work)
        );
        let body = format!(
            "printf child > '{}/nested'\nprintf x >> '{}/nested'\nif printf no > '{}/readonly'; then exit 81; fi\nif : > '{}/readonly'; then exit 82; fi\nif sh -c 'exit 0'; then exit 0; else exit 83; fi\n",
            toml_path(&data),
            toml_path(&data),
            toml_path(&read),
            toml_path(&read)
        );
        let mut p = sandbox_shell(&work, &body, &rules);
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert_eq!(
            std::fs::read_to_string(read.join("readonly")).unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(data.join("nested")).unwrap(),
            "childx"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_empty_file_rules_fail_before_user_code() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let root = tmp_dir("sandbox-empty");
        let marker = root.join("executed");
        let mut p = make(
            &format!(
                "[program.t]\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"printf executed > '{}' \"]\nstartretries = 0\nsandbox = {{ file = [] }}\n",
                toml_path(&marker)
            ),
            "sandbox-empty",
        );
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Fatal);
        assert_eq!(p.state(), ProgramState::Fatal);
        assert!(!marker.exists());
        assert!(
            p.last_exit().unwrap().contains("Permission denied"),
            "{:?}",
            p.last_exit()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    fn python3_path() -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("python3"))
            .find(|candidate| candidate.is_file())
            .and_then(|candidate| std::fs::canonicalize(candidate).ok())
    }

    /// `rw` must allow truncation and reparenting (REFER), while `r` must
    /// deny both. `rename(2)` is called through `python3` on purpose:
    /// coreutils `mv` falls back to copy+unlink on `EXDEV` and would mask a
    /// Landlock denial.
    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_rw_allows_truncate_and_reparenting_but_r_does_not() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let Some(python) = python3_path() else {
            eprintln!("NOT RUN: python3 is required to exercise rename(2) directly");
            return;
        };
        let root = tmp_dir("sandbox-rename");
        let work = root.join("work");
        let src = root.join("src");
        let dst = root.join("dst");
        let ro = root.join("ro");
        for dir in [&work, &src, &dst, &ro] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(src.join("file"), "hello").unwrap();
        std::fs::write(ro.join("file"), "keep").unwrap();

        let mut rules = format!(
            "\"/usr:r\", \"/etc:r\", \"{}:r\", \"{}:rw\", \"{}:rw\", \"{}:r\"",
            toml_path(&work),
            toml_path(&src),
            toml_path(&dst),
            toml_path(&ro)
        );
        if let Some(dir) = python.parent() {
            rules.push_str(&format!(", \"{}:r\"", toml_path(dir)));
        }

        let py = python.display();
        let body = format!(
            "truncate -s 0 '{s}/file' || exit 11\n\
             if truncate -s 0 '{r}/file'; then exit 12; fi\n\
             : > '{s}/file' || exit 13\n\
             printf payload > '{s}/file' || exit 14\n\
             '{py}' -c 'import os,sys; os.rename(sys.argv[1], sys.argv[2])' '{s}/file' '{s}/renamed' || exit 15\n\
             '{py}' -c 'import os,sys; os.rename(sys.argv[1], sys.argv[2])' '{s}/renamed' '{d}/moved' || exit 16\n\
             if '{py}' -c 'import os,sys; os.rename(sys.argv[1], sys.argv[2])' '{r}/file' '{r}/other'; then exit 17; fi\n\
             if '{py}' -c 'import os,sys; os.rename(sys.argv[1], sys.argv[2])' '{d}/moved' '{r}/moved'; then exit 18; fi\n\
             printf done > '{s}/done'\n",
            s = src.display(),
            r = ro.display(),
            d = dst.display(),
            py = py,
        );
        let mut p = sandbox_shell(&work, &body, &rules);
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert!(
            src.join("done").exists(),
            "script must reach the end: {:?}",
            p.last_exit()
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("moved")).unwrap(),
            "payload",
            "same-dir and rw→rw renames must succeed"
        );
        assert_eq!(std::fs::read_to_string(ro.join("file")).unwrap(), "keep");
        assert!(
            !ro.join("other").exists(),
            "rename inside `r` must be denied"
        );
        assert!(!ro.join("moved").exists(), "rename into `r` must be denied");
        assert!(!src.join("file").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Regression: the prepared handle must outlive `Command::spawn`; dropping
    /// it with the `pre_exec` closures would remove a cgroup that still has
    /// the running child as a member.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_handle_is_held_for_the_child_and_released_after_exit() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let mut p = make(
            "[program.t]\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"exit 0\"]\nstartsecs = 0.0\nrestart = \"no\"\nsandbox = { file = [\"/usr:r\", \"/etc:r\"] }\n",
            "sandbox-own",
        );
        p.spawn();
        assert!(
            p.sandbox.as_ref().is_some_and(|s| s.is_active()),
            "the sandbox handle must be retained while the child runs"
        );
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert!(p.sandbox.is_none(), "exit must release the handle");

        // A second run gets a fresh handle; stop and repeated stop must not
        // double-clean or panic.
        p.spawn();
        assert!(p.sandbox.is_some());
        p.stop();
        assert!(p.sandbox.is_none());
        p.stop();
        assert!(p.sandbox.is_none());
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_prepare_failure_leaves_no_handle() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let mut def = resolved(
            "[program.t]\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"exit 0\"]\nstartretries = 0\nsandbox = { file = [\"/usr:r\"] }\n",
        );
        def.sandbox = Some(SandboxSpec {
            cpu: None,
            mem: None,
            file: Some(vec![FileRule {
                path: PathBuf::from("/nonexistent-ak-sandbox-dir"),
                access: FileRuleAccess::Read,
            }]),
        });
        let mut p = ManagedProgram::new(def, tmp_dir("sandbox-prep-fail"), 100);
        p.spawn();
        assert_eq!(p.state(), ProgramState::Fatal);
        assert!(p.sandbox.is_none(), "a failed prepare must leave no handle");
        assert!(
            p.last_exit().unwrap().contains("sandbox"),
            "{:?}",
            p.last_exit()
        );
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_spawn_failure_reports_sandbox_and_leaves_no_handle() {
        if let Err(error) = crate::sandbox::landlock::available_for_tests() {
            eprintln!("NOT RUN: Landlock kernel test: {error:#}");
            return;
        }
        let mut p = make(
            "[program.t]\ncommand = \"/nonexistent-ak-binary\"\nstartretries = 0\nsandbox = { file = [\"/usr:r\", \"/etc:r\"] }\n",
            "sandbox-spawn-fail",
        );
        p.spawn();
        assert_eq!(p.state(), ProgramState::Fatal);
        assert!(p.sandbox.is_none(), "a failed spawn must leave no handle");
        assert!(
            p.last_exit().unwrap().contains("sandbox"),
            "{:?}",
            p.last_exit()
        );
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_capability_failure_never_executes_user_command() {
        let root = tmp_dir("sandbox-cgroup-fail");
        let marker = root.join("executed");
        let mut p = make(
            &format!(
                "[program.t]\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"printf executed > '{}' \"]\nstartretries = 0\nsandbox = {{ cpu = 1 }}\n",
                toml_path(&marker)
            ),
            "sandbox-cgroup-fail",
        );
        p.spawn();
        drive(&mut p, |p| {
            matches!(p.state(), ProgramState::Fatal | ProgramState::Running)
        });
        // Fatal is also reached when a quickly-exiting command misses
        // `startsecs` (startretries = 0). Only a sandbox refusal proves the
        // capability path, and only that path may not have run the command.
        let refused = p
            .last_exit()
            .is_some_and(|message| message.contains("sandbox"));
        if p.state() == ProgramState::Fatal && refused {
            assert!(!marker.exists());
            assert!(
                p.last_exit().unwrap().contains("sandbox"),
                "{:?}",
                p.last_exit()
            );
        } else {
            eprintln!(
                "NOT RUN: an eligible cgroup ancestor exists in this environment; \
                 the capability-failure path is not exercised"
            );
        }
        p.stop();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_lifecycle_cleans_created_leaf() {
        let root = tmp_dir("sandbox-cgroup-life");
        let mut p = make(
            "[program.t]\ncommand = \"sleep 30\"\nstartsecs = 0.05\nstartretries = 0\nsandbox = { cpu = 0.5, mem = \"64MB\" }\n",
            "sandbox-cgroup-life",
        );
        p.spawn();
        drive(&mut p, |p| {
            matches!(p.state(), ProgramState::Running | ProgramState::Fatal)
        });
        let Some(path) = p
            .sandbox
            .as_ref()
            .and_then(|sandbox| sandbox.test_cgroup_path())
            .map(Path::to_path_buf)
        else {
            eprintln!("NOT RUN: no writable delegated cgroup; real lifecycle not exercised");
            let _ = std::fs::remove_dir_all(root);
            return;
        };
        assert!(path.is_dir());
        p.stop();
        assert!(!path.exists(), "leaf must be removed after stop");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn restarts_and_reaches_stable_running() {
        let mut p = make(&slow_exit("restart = \"always\"\n"), "restart");
        p.spawn();
        drive(&mut p, |p| {
            p.total_exits() >= 2 && p.state() == ProgramState::Running
        });
        assert_eq!(p.state(), ProgramState::Running);
        assert!(
            p.total_exits() >= 2,
            "expected restarts, exits={}",
            p.total_exits()
        );
        p.stop();
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[test]
    fn fatal_after_start_budget() {
        let mut p = make(&fast_exit("startretries = 2\n"), "fatal");
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Fatal);
        assert_eq!(p.state(), ProgramState::Fatal);
        assert!(p.fatal_reason().unwrap().contains("start failed"));
        p.stop();
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[test]
    fn never_policy_stays_exited() {
        let mut p = make(&slow_exit("restart = \"no\"\n"), "never");
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited);
        for _ in 0..5 {
            p.tick(Instant::now());
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(p.state(), ProgramState::Exited, "must stay exited");
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// control-plane spec: before the first observed exit every structured
    /// field is `None` (the raw `last_exit` string may still be absent).
    #[test]
    fn structured_exit_info_is_empty_before_the_first_exit() {
        let p = make(&slow_exit("restart = \"no\"\n"), "no-exit-yet");
        assert_eq!(p.last_exit_code(), None);
        assert_eq!(p.last_exit_signal(), None);
        assert_eq!(p.last_exit_duration_secs(), None);
        assert_eq!(p.last_exit_error(), None);
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// control-plane spec: an exit code ends up in `last_exit_code`, with the
    /// run's duration, and leaves `last_exit_signal` / `last_exit_error` null.
    #[test]
    fn structured_exit_info_records_the_exit_code() {
        let mut p = make(&fast_exit("startretries = 0\n"), "exit-code");
        p.spawn();
        drive(&mut p, |p| p.last_exit_code().is_some());
        assert_eq!(p.last_exit_code(), Some(3));
        assert_eq!(p.last_exit_signal(), None);
        assert!(
            p.last_exit_duration_secs().is_some_and(|s| s > 0.0),
            "{:?}",
            p.last_exit_duration_secs()
        );
        assert_eq!(p.last_exit_error(), None);
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// control-plane spec: a signal death fills `last_exit_signal` and leaves
    /// `last_exit_code` null.
    #[cfg(unix)]
    #[test]
    fn structured_exit_info_records_the_signal() {
        let mut p = make(&slow_exit("restart = \"no\"\n"), "exit-signal");
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Running);
        assert_eq!(p.state(), ProgramState::Running);
        crate::platform::send_signal(p.pid().unwrap(), crate::platform::Signal::Term)
            .expect("SIGTERM delivered");
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert_eq!(p.last_exit_code(), None);
        assert_eq!(p.last_exit_signal(), Some(libc::SIGTERM));
        assert!(
            p.last_exit_duration_secs().is_some_and(|s| s > 0.0),
            "{:?}",
            p.last_exit_duration_secs()
        );
        assert_eq!(p.last_exit_error(), None);
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// control-plane spec: a run attempt that produces no child records the
    /// failure reason and no exit status.
    #[test]
    fn structured_exit_info_records_a_failed_start() {
        let mut p = make(
            "[program.t]\ncommand = \"/nonexistent/ak-test-binary\"\nstartsecs = 0.05\nstartretries = 0\n",
            "start-fail",
        );
        p.spawn();
        assert_eq!(p.state(), ProgramState::Fatal);
        let reason = p.last_exit_error().expect("failure reason recorded");
        assert!(reason.starts_with("spawn error: "), "{reason}");
        assert_eq!(p.last_exit_code(), None);
        assert_eq!(p.last_exit_signal(), None);
        assert_eq!(p.last_exit_duration_secs(), None);
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// process-management: `startsecs = 0.0` means "spawned is started" for the
    /// daemon host too. A one-shot that already exited before the first tick is
    /// a normal exit — the historical exit-first ordering turned it into a
    /// failed start (and into FATAL after the retry budget).
    #[test]
    fn zero_startsecs_promotes_before_observing_an_exit() {
        let config = if cfg!(windows) {
            "[program.t]\ncommand = \"cmd\"\nargs = [\"/c\", \"exit\", \"0\"]\nstartsecs = 0.0\nrestart = \"no\"\nstartretries = 0\n"
        } else {
            "[program.t]\ncommand = \"sh\"\nargs = [\"-c\", \"exit 0\"]\nstartsecs = 0.0\nrestart = \"no\"\nstartretries = 0\n"
        };
        let mut p = make(config, "zero-startsecs");
        p.spawn();
        // Let the child exit before the first tick: that ordering is exactly
        // what the daemon host used to misclassify.
        thread::sleep(Duration::from_millis(50));
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited, "{:?}", p.last_exit());
        assert_eq!(p.start_failures, 0, "{:?}", p.last_exit());
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// control-plane spec: the next normal exit clears the failure reason.
    #[test]
    fn structured_exit_info_clears_the_failure_reason_on_the_next_exit() {
        let mut p = make(
            "[program.t]\ncommand = \"/nonexistent/ak-test-binary\"\nstartsecs = 0.05\nstartretries = 0\n",
            "start-fail-then-exit",
        );
        p.spawn();
        assert!(p.last_exit_error().is_some());
        // Same program, now able to spawn: the next observed exit wins.
        p.def.command = if cfg!(windows) {
            "cmd".into()
        } else {
            "sh".into()
        };
        p.def.args = if cfg!(windows) {
            vec!["/c".into(), "exit 3".into()]
        } else {
            vec!["-c".into(), "exit 3".into()]
        };
        p.spawn();
        drive(&mut p, |p| p.last_exit_code().is_some());
        assert_eq!(p.last_exit_code(), Some(3));
        assert_eq!(p.last_exit_error(), None);
        assert!(p.last_exit_duration_secs().is_some_and(|s| s > 0.0));
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[test]
    fn stops_running_program_and_writes_logs() {
        let mut p = make(
            &format!(
                "[program.t]\ncommand = \"{}\"\nstartsecs = 0.2\n",
                if cfg!(windows) {
                    "ping -n 30 127.0.0.1"
                } else {
                    "sleep 30"
                }
            ),
            "stop",
        );
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Running);
        assert!(p.is_running());
        let t0 = Instant::now();
        p.stop();
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "stop should be quick"
        );
        assert_eq!(p.state(), ProgramState::Stopped);
        assert!(p.log_dir.join("t.out.log").exists());
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[test]
    fn on_failure_respects_expected_exit_codes() {
        // exits 0 which IS expected -> no restart, stays exited
        let mut p = make(
            &slow_exit("restart = \"on-failure\"\nexit_codes = [0]\n"),
            "expect",
        );
        p.spawn();
        drive(&mut p, |p| p.state() == ProgramState::Exited);
        assert_eq!(p.state(), ProgramState::Exited);
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[test]
    fn on_failure_restarts_on_unexpected_exit_code() {
        // exits 0 but only 3 is expected -> restart and run again
        let mut p = make(
            &slow_exit("restart = \"on-failure\"\nexit_codes = [3]\n"),
            "unexpected",
        );
        p.spawn();
        drive(&mut p, |p| {
            p.total_exits() >= 1 && p.state() == ProgramState::Running
        });
        assert_eq!(p.state(), ProgramState::Running);
        p.stop();
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    // -- health_confirmed (run-daemon-first task 4.1) ------------------------

    /// A program without a health check is confirmed the moment it spawns.
    #[test]
    fn health_confirmed_immediately_without_health_check() {
        let mut p = make(&slow_exit("restart = \"always\"\n"), "hc-none");
        assert!(!p.health_confirmed(), "not confirmed before spawn");
        p.spawn();
        assert!(
            p.health_confirmed(),
            "no health check → nothing to wait on, confirmed at spawn"
        );
        p.stop();
        assert!(!p.health_confirmed(), "confirmation resets with the child");
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// A program with a health check stays unconfirmed until its first
    /// successful probe, then flips to confirmed.
    #[test]
    fn health_confirmed_only_after_first_successful_probe() {
        let mut p = make(
            &format!(
                "[program.t]\ncommand = \"{}\"\nstartsecs = 0.05\nhealth_check = \"true\"\nhealth_interval = 0.1\nhealth_retries = 1\n",
                if cfg!(windows) {
                    "cmd /c ping -n 30 127.0.0.1"
                } else {
                    "sleep 30"
                }
            ),
            "hc-check",
        );
        p.spawn();
        assert!(!p.health_confirmed(), "checked program starts unconfirmed");
        // A failing probe before confirmation does not confirm it.
        p.record_health(false, Instant::now());
        assert!(!p.health_confirmed(), "a failed probe must not confirm");
        // The first success confirms.
        p.record_health(true, Instant::now());
        assert!(p.health_confirmed(), "first success confirms health");
        p.stop();
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    /// guard-remove-until-stopped task 1.1: the shared removal predicate
    /// covers all seven states — running/starting/stopping/backoff refuse,
    /// stopped/exited/fatal allow.
    #[test]
    fn removable_covers_all_seven_states() {
        let cases = [
            (ProgramState::Running, false),
            (ProgramState::Starting, false),
            (ProgramState::Stopping, false),
            (ProgramState::Backoff, false),
            (ProgramState::Stopped, true),
            (ProgramState::Exited, true),
            (ProgramState::Fatal, true),
        ];
        for (state, want) in cases {
            assert_eq!(
                state.removable(),
                want,
                "state {state} must {}be removable",
                if want { "" } else { "not " }
            );
        }
    }

    /// Backoff is deliberately not exempt: no child process exists, but an
    /// automatic restart is scheduled and removing the definition now would
    /// resurrect it (design D2).
    #[test]
    fn backoff_is_not_exempt_from_removal_guard() {
        let mut p = make(&fast_exit("max_restarts = 5"), "rm-backoff");
        p.spawn();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            p.tick(Instant::now());
            if p.state() == ProgramState::Backoff {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(p.state(), ProgramState::Backoff);
        assert!(p.pid().is_none(), "backoff has no live child");
        assert!(
            !p.state().removable(),
            "backoff blocks removal even without a child process"
        );
        p.stop();
        assert!(
            p.state().removable(),
            "an explicit stop converges to a removable state"
        );
        let _ = std::fs::remove_dir_all(p.log_dir.clone());
    }

    #[cfg(unix)]
    fn user(uid: u32, gid: u32, groups: &[u32]) -> UserSpec {
        UserSpec {
            name: format!("u{uid}"),
            uid,
            gid,
            groups: groups.to_vec(),
            home: PathBuf::from(format!("/home/u{uid}")),
            shell: PathBuf::from("/bin/sh"),
        }
    }

    #[cfg(unix)]
    fn group(gid: u32) -> GroupSpec {
        GroupSpec {
            name: format!("g{gid}"),
            gid,
        }
    }

    #[cfg(unix)]
    #[test]
    fn spawn_identity_noop_without_identity_options() {
        assert_eq!(spawn_identity(None, None, None, 1000, 1000), None);
    }

    /// Root dropping to another user: uid, primary gid and the supplemental
    /// group list all switch, with the effective gid folded in exactly once.
    #[cfg(unix)]
    #[test]
    fn spawn_identity_root_drop_installs_groups() {
        let id = spawn_identity(Some(&user(1000, 1000, &[1000, 27])), None, None, 0, 0).unwrap();
        assert_eq!(id.run_uid, 1000);
        assert_eq!(id.effective_gid, 1000);
        assert!(id.set_uid && id.set_gid);
        assert_eq!(id.groups, Some(vec![1000, 27]), "no duplicate gid");
        assert_eq!(id.umask, None);
    }

    /// Root staying root: no privilege drop, so supplementary groups are
    /// left alone (only the explicit group switch, if any, applies).
    #[cfg(unix)]
    #[test]
    fn spawn_identity_root_staying_root_skips_setgroups() {
        let id = spawn_identity(Some(&user(0, 0, &[0])), None, Some(0o027), 0, 0).unwrap();
        assert!(!id.set_uid && !id.set_gid);
        assert_eq!(id.groups, None);
        assert_eq!(id.umask, Some(0o027));
    }

    /// Non-root switching to a group it already belongs to: only `setgid`,
    /// never `setgroups` (that requires root).
    #[cfg(unix)]
    #[test]
    fn spawn_identity_non_root_group_switch_is_setgid_only() {
        let id = spawn_identity(
            Some(&user(1000, 1000, &[1000, 2000])),
            Some(&group(2000)),
            None,
            1000,
            1000,
        )
        .unwrap();
        assert!(!id.set_uid);
        assert!(id.set_gid);
        assert_eq!(id.effective_gid, 2000);
        assert_eq!(id.groups, None, "non-root must not call setgroups");
    }

    /// The same account with no group/umask needs no pre-exec work at all.
    #[cfg(unix)]
    #[test]
    fn spawn_identity_same_account_is_noop() {
        assert_eq!(
            spawn_identity(Some(&user(1000, 1000, &[1000])), None, None, 1000, 1000),
            None
        );
    }

    /// `umask` alone still warrants the switch, with no identity syscalls.
    #[cfg(unix)]
    #[test]
    fn spawn_identity_umask_only() {
        let id = spawn_identity(None, None, Some(0o077), 1000, 1000).unwrap();
        assert!(!id.set_uid && !id.set_gid);
        assert_eq!(id.groups, None);
        assert_eq!(id.umask, Some(0o077));
    }

    /// process-management: `HOME`/`USER` come from the passwd record unless
    /// `[program.x.env]` sets them — and this holds even when the identity
    /// switch itself is a no-op (the test runs as the daemon's own user).
    #[cfg(unix)]
    #[test]
    fn identity_environment_is_injected_only_when_absent() {
        // SAFETY: plain getters.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let spec = UserSpec {
            name: "ak-identity-test".to_string(),
            uid,
            gid,
            groups: vec![gid],
            home: PathBuf::from("/tmp/ak-identity-home"),
            shell: PathBuf::from("/bin/sh"),
        };
        for (tag, extra, want_home) in [
            ("identity-env-inject", "", "/tmp/ak-identity-home"),
            (
                "identity-env-explicit",
                "[program.t.env]\nHOME = \"/srv/app\"\n",
                "/srv/app",
            ),
        ] {
            let mut def = resolved(&format!(
                "[program.t]\ncommand = 'sh'\nargs = ['-c', 'echo \"$HOME|$USER\"']\n\
                 startsecs = 0.05\nrestart = \"no\"\n{extra}"
            ));
            def.user = Some(spec.clone());
            let mut p = ManagedProgram::new(def, tmp_dir(tag), 100);
            p.spawn();
            drive(&mut p, |p| p.state() == ProgramState::Exited);
            let log = p.log_dir.join("t.out.log");
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut text = String::new();
            while Instant::now() < deadline {
                text = std::fs::read_to_string(&log).unwrap_or_default();
                if !text.trim().is_empty() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let line = text.lines().last().unwrap_or_default().trim();
            assert_eq!(
                line,
                format!("{want_home}|ak-identity-test"),
                "identity environment ({tag}): {text:?}"
            );
            let _ = std::fs::remove_dir_all(p.log_dir.clone());
        }
    }

    /// The spawn-mode predicates the stop path relies on (design D5 / D2 of
    /// `dev-webui-program-logs`): the daemon and the prefixed foreground
    /// shape own a process group; the direct and captured foreground shapes
    /// stay in `ak dev`'s group and stop by pid.
    #[test]
    fn spawn_mode_predicates_match_the_contract() {
        assert_eq!(SpawnMode::default(), SpawnMode::Daemon);
        assert!(SpawnMode::Daemon.own_process_group());
        assert!(!SpawnMode::Daemon.stops_by_pid());
        assert!(!SpawnMode::DevDirect.own_process_group());
        assert!(SpawnMode::DevDirect.stops_by_pid());
        assert!(!SpawnMode::DevCaptured.own_process_group());
        assert!(SpawnMode::DevCaptured.stops_by_pid());
        assert!(SpawnMode::DevPrefixed.own_process_group());
        assert!(!SpawnMode::DevPrefixed.stops_by_pid());
        // The builder selects the shape without changing anything else.
        let def = resolved("[program.t]\ncommand = 'sh'");
        let p =
            ManagedProgram::new(def, tmp_dir("mode"), 100).with_spawn_mode(SpawnMode::DevCaptured);
        assert_eq!(p.spawn_mode(), SpawnMode::DevCaptured);
    }

    /// `last_outcome`: none before an exit, the numeric code on a normal exit,
    /// the signal number on a signalled one, and none again for a spawn that
    /// produced no child.
    #[test]
    fn last_outcome_reports_code_and_signal() {
        let def = resolved("[program.t]\ncommand = 'sh'");
        let mut p = ManagedProgram::new(def, tmp_dir("outcome"), 100);
        assert_eq!(p.last_outcome(), ExitOutcome::None, "no exit yet");

        p.last_code = Some(7);
        assert_eq!(p.last_outcome(), ExitOutcome::Code(7));

        p.last_code = None;
        p.last_signal = Some(9);
        assert_eq!(p.last_outcome(), ExitOutcome::Signalled(9));

        p.last_error = Some("spawn error: not found".to_string());
        assert_eq!(
            p.last_outcome(),
            ExitOutcome::None,
            "a failed spawn carries no exit outcome"
        );
    }
}
