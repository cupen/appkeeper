//! Platform-specific bits: child-process-tree cleanup on Windows, graceful
//! SIGTERM + process-group kill on Unix, and the whitelist `signal` action.

use std::time::Duration;

/// Convert a wait timeout into `WaitForSingleObject`'s millisecond argument.
/// Pure so it can be unit-tested on every platform.
#[cfg_attr(not(windows), allow(dead_code))]
fn wait_timeout_millis(timeout: Duration) -> u32 {
    let millis = timeout.as_millis();
    if millis > u32::MAX as u128 {
        u32::MAX
    } else {
        millis as u32
    }
}

/// Are both of `ak`'s stdin and stdout terminals? `ak dev` single-program
/// terminal mode is chosen from this (design D2).
pub fn stdio_is_tty() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Whitelisted signals for the `signal` action (actions spec): TERM, INT,
/// HUP, QUIT, USR1, USR2. KILL/STOP/CONT are deliberately excluded and
/// rejected with an explanation by [`Signal::parse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Int,
    Hup,
    Quit,
    Usr1,
    Usr2,
}

impl Signal {
    /// Canonical uppercase name.
    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "TERM",
            Signal::Int => "INT",
            Signal::Hup => "HUP",
            Signal::Quit => "QUIT",
            Signal::Usr1 => "USR1",
            Signal::Usr2 => "USR2",
        }
    }

    /// Case-insensitive whitelist parse; an optional `SIG` prefix is accepted
    /// (`sigusr1` == `USR1` == `usr1`). Off-whitelist names are rejected with
    /// an explanatory message (KILL/STOP/CONT get their reasons spelled out).
    pub fn parse(s: &str) -> Result<Signal, String> {
        let t = s.trim().to_ascii_uppercase();
        let t = t.strip_prefix("SIG").unwrap_or(&t);
        match t {
            "TERM" => Ok(Signal::Term),
            "INT" => Ok(Signal::Int),
            "HUP" => Ok(Signal::Hup),
            "QUIT" => Ok(Signal::Quit),
            "USR1" => Ok(Signal::Usr1),
            "USR2" => Ok(Signal::Usr2),
            "KILL" => Err(format!(
                "signal {s:?} is not in the whitelist (TERM, INT, HUP, QUIT, USR1, USR2); \
                 to stop the program use `ak stop <name>` instead of KILL"
            )),
            "STOP" | "CONT" => Err(format!(
                "signal {s:?} is not in the whitelist (TERM, INT, HUP, QUIT, USR1, USR2); \
                 STOP/CONT would freeze/resume the process behind the supervisor's back \
                 and distort its state machine"
            )),
            other => Err(format!(
                "signal {other:?} is not in the whitelist (TERM, INT, HUP, QUIT, USR1, USR2)"
            )),
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use super::Signal;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    /// Owns a Windows job object the child was assigned to. When the handle is
    /// dropped — or appkeeper itself dies — every process left in the job is
    /// killed by the kernel, so no orphaned grandchildren survive.
    pub struct JobHandle(HANDLE);

    // HANDLE is just a raw pointer; the job object is safe to use from any thread.
    unsafe impl Send for JobHandle {}
    unsafe impl Sync for JobHandle {}

    impl JobHandle {
        pub fn attach(child: &Child) -> Option<Self> {
            Self::attach_handle(child.as_raw_handle() as HANDLE)
        }

        /// Attach a child whose raw process handle comes from another spawner
        /// (the ConPTY path of `portable-pty`).
        pub fn attach_raw(raw: std::os::windows::io::RawHandle) -> Option<Self> {
            Self::attach_handle(raw as HANDLE)
        }

        fn attach_handle(process: HANDLE) -> Option<Self> {
            // SAFETY: `process` is a live process handle for the duration of
            // the attach; all handles allocated here are closed on failure.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const std::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    CloseHandle(job);
                    return None;
                }
                if AssignProcessToJobObject(job, process) == 0 {
                    // Can fail if the parent chain already puts us in an
                    // incompatible job; the child is still killable directly.
                    CloseHandle(job);
                    return None;
                }
                Some(JobHandle(job))
            }
        }

        /// Terminate every process in the job object (`TerminateJobObject`).
        pub fn terminate(&self) -> bool {
            // SAFETY: the handle is owned by this JobHandle and stays open
            // until Drop.
            unsafe { TerminateJobObject(self.0, 1) != 0 }
        }

        /// Wait up to `timeout` for the job to become empty (its active
        /// process count reaches zero). Returns true when the job is empty.
        pub fn wait_empty(&self, timeout: Duration) -> bool {
            let millis = crate::platform::wait_timeout_millis(timeout);
            // SAFETY: the handle is owned by this JobHandle and stays open
            // until Drop.
            let waited = unsafe { WaitForSingleObject(self.0, millis) };
            waited == WAIT_OBJECT_0
        }
    }

    impl Drop for JobHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// POSIX signals do not exist on Windows: the `signal` action refuses
    /// loudly instead of silently degrading (actions spec).
    pub fn send_signal(_pid: u32, sig: Signal) -> Result<(), String> {
        Err(format!(
            "the signal action is not supported on windows (cannot deliver {}); \
             use `ak restart <name>` for equivalent service control",
            sig.name()
        ))
    }

    /// POSIX process groups do not exist on Windows; forwarding a Ctrl+C
    /// signal to a program group is a Unix-only refinement (the job-object
    /// stop path still covers the whole tree).
    pub fn send_group_signal(_pid: u32, _sig: Signal) -> Result<(), String> {
        Err("process-group signal forwarding is not supported on windows".into())
    }

    /// No POSIX terminal mode to save/restore on Windows.
    pub struct RawTerminalGuard;

    impl RawTerminalGuard {
        pub fn enter_keep_isig() -> std::io::Result<Option<Self>> {
            Ok(None)
        }
        pub fn restore(&mut self) {}
    }

    /// Terminal dimensions are not queried via termios on Windows; the pty
    /// keeps portable-pty's default size.
    pub fn terminal_size() -> Option<(u16, u16)> {
        None
    }

    /// Stdin readiness poll is Unix-only; on Windows the forwarding reader
    /// simply blocks on stdin.
    pub fn poll_stdin(_timeout: Duration) -> bool {
        true
    }

    /// SIGWINCH does not exist on Windows.
    pub fn install_winch_watcher<F: Fn() + Send + 'static>(_on_resize: F) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(unix)]
mod imp {
    use std::process::Child;
    use std::time::Duration;

    use super::Signal;

    /// Placeholder: on Unix, stopping is done with signals instead of a job object.
    pub struct JobHandle;

    impl JobHandle {
        pub fn attach(_child: &Child) -> Option<Self> {
            None
        }
    }

    /// Ask a child's whole process group to terminate gracefully.
    /// The child was started with `Command::process_group(0)`, so its pgid
    /// equals its pid.
    pub fn terminate_gracefully(pid: u32) -> bool {
        // SAFETY: killpg(2) with a plain signal is always memory-safe.
        unsafe { libc::killpg(pid as libc::pid_t, libc::SIGTERM) == 0 }
    }

    /// Hard-kill a child's whole process group.
    pub fn kill_group(pid: u32) -> bool {
        // SAFETY: killpg(2) with a plain signal is always memory-safe.
        unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) == 0 }
    }

    /// Is any process still a member of this process group? `kill(-pgid, 0)`
    /// is a single O(1) syscall: `ESRCH` means the group is empty; `0` (or
    /// `EPERM`, a group we cannot signal) means at least one member remains.
    pub fn group_alive(pgid: u32) -> bool {
        // pgid 0 would probe our own group and values beyond pid_t overflow
        // when negated; neither can name a process group.
        if pgid == 0 || pgid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: kill(2) with signal 0 only performs an existence check.
        let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    /// Deliver one whitelist signal to the pid itself — never its process
    /// group (group cleanup is `stop`'s semantics, actions spec).
    pub fn send_signal(pid: u32, sig: Signal) -> Result<(), String> {
        let n = match sig {
            Signal::Term => libc::SIGTERM,
            Signal::Int => libc::SIGINT,
            Signal::Hup => libc::SIGHUP,
            Signal::Quit => libc::SIGQUIT,
            Signal::Usr1 => libc::SIGUSR1,
            Signal::Usr2 => libc::SIGUSR2,
        };
        // SAFETY: kill(2) with a plain signal is always memory-safe.
        let rc = unsafe { libc::kill(pid as libc::pid_t, n) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "failed to deliver {} to pid {pid}: {}",
                sig.name(),
                std::io::Error::last_os_error()
            ))
        }
    }

    /// Deliver a whitelist signal to a whole process group (`killpg`).
    pub fn send_group_signal(pid: u32, sig: Signal) -> Result<(), String> {
        let n = match sig {
            Signal::Term => libc::SIGTERM,
            Signal::Int => libc::SIGINT,
            Signal::Hup => libc::SIGHUP,
            Signal::Quit => libc::SIGQUIT,
            Signal::Usr1 => libc::SIGUSR1,
            Signal::Usr2 => libc::SIGUSR2,
        };
        // SAFETY: killpg(2) with a plain signal is always memory-safe.
        let rc = unsafe { libc::killpg(pid as libc::pid_t, n) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "failed to deliver {} to process group {pid}: {}",
                sig.name(),
                std::io::Error::last_os_error()
            ))
        }
    }

    /// Saved terminal attributes for the foreground single-program pty mode:
    /// enter non-canonical, no-echo mode while keeping `ISIG` (Ctrl+C still
    /// reaches `ak dev`), and restore on drop (and explicitly before exit).
    pub struct RawTerminalGuard {
        original: libc::termios,
        active: bool,
    }

    impl RawTerminalGuard {
        pub fn enter_keep_isig() -> std::io::Result<Option<Self>> {
            // SAFETY: `termios` is a plain C struct; zeroed is a valid start
            // and tcgetattr fills it in.
            let mut original: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: fd 0 is a terminal in this path; tcgetattr writes into
            // our own struct.
            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut original) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut raw = original;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            // SAFETY: same contract as above; TCSANOW applies immediately.
            if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Some(Self {
                original,
                active: true,
            }))
        }

        pub fn restore(&mut self) {
            if self.active {
                // SAFETY: restores the exact attributes saved above.
                unsafe {
                    libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original);
                }
                self.active = false;
            }
        }
    }

    impl Drop for RawTerminalGuard {
        fn drop(&mut self) {
            self.restore();
        }
    }

    /// Current terminal dimensions `(rows, cols)` from stdout, falling back
    /// to stdin. `None` when neither is a terminal or the size is unusable.
    pub fn terminal_size() -> Option<(u16, u16)> {
        for fd in [libc::STDOUT_FILENO, libc::STDIN_FILENO] {
            // SAFETY: winsize is a plain C struct; ioctl writes into it.
            let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
            // SAFETY: TIOCGWINSZ reads the terminal size into our struct.
            if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ as _, &mut ws) } == 0
                && ws.ws_row > 0
                && ws.ws_col > 0
            {
                return Some((ws.ws_row, ws.ws_col));
            }
        }
        None
    }

    /// Wait up to `timeout` for stdin to become readable (or hang up).
    pub fn poll_stdin(timeout: Duration) -> bool {
        let ms = crate::platform::wait_timeout_millis(timeout).min(i32::MAX as u32) as i32;
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll(2) over one stack struct we own.
        let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
        rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
    }

    use std::sync::atomic::{AtomicBool, Ordering};
    static WINCH_PENDING: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_winch(_signal: libc::c_int) {
        WINCH_PENDING.store(true, Ordering::Relaxed);
    }

    /// Install a `SIGWINCH` handler and a watcher thread that calls
    /// `on_resize` whenever the terminal was resized. The handler only sets a
    /// lock-free flag; the actual pty resize runs on the watcher thread.
    pub fn install_winch_watcher<F: Fn() + Send + 'static>(on_resize: F) -> Result<(), String> {
        // SAFETY: zeroed sigaction is a valid starting point; only fields the
        // kernel reads are set below.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handle_winch as *const () as usize;
        action.sa_flags = libc::SA_RESTART;
        // SAFETY: sigemptyset initialises our mask storage.
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        // SAFETY: the action pointer stays valid for the call.
        if unsafe { libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut()) } != 0 {
            return Err(format!(
                "failed to install the SIGWINCH handler: {}",
                std::io::Error::last_os_error()
            ));
        }
        std::thread::Builder::new()
            .name("ak-winch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(30));
                    if WINCH_PENDING.swap(false, Ordering::Relaxed) {
                        on_resize();
                    }
                }
            })
            .map(|_| ())
            .map_err(|e| format!("failed to spawn the SIGWINCH watcher: {e}"))
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// The `signal` action whitelist parses case-insensitively (with or
    /// without a SIG prefix) and rejects everything else with reasons.
    #[test]
    fn signal_parse_whitelist() {
        for (text, want) in [
            ("TERM", Signal::Term),
            ("term", Signal::Term),
            ("sigusr1", Signal::Usr1),
            ("Usr2", Signal::Usr2),
            (" INT ", Signal::Int),
            ("HUP", Signal::Hup),
            ("QUIT", Signal::Quit),
        ] {
            assert_eq!(Signal::parse(text).unwrap(), want, "{text:?}");
        }
        // KILL is rejected with the stop alternative spelled out.
        let e = Signal::parse("KILL").err().unwrap();
        assert!(e.contains("whitelist") && e.contains("stop"), "{e}");
        // STOP/CONT are rejected as state-distorting.
        for bad in ["STOP", "CONT"] {
            let e = Signal::parse(bad).err().unwrap();
            assert!(
                e.contains("whitelist") && e.contains("state machine"),
                "{e}"
            );
        }
        // Anything else is plainly off-list.
        assert!(Signal::parse("PWR").unwrap_err().contains("whitelist"));
        // The canonical round-trip.
        for s in [
            Signal::Term,
            Signal::Int,
            Signal::Hup,
            Signal::Quit,
            Signal::Usr1,
            Signal::Usr2,
        ] {
            assert_eq!(Signal::parse(s.name()).unwrap(), s);
        }
    }

    /// unix: a whitelist signal reaches the pid and terminates the child.
    #[test]
    #[cfg(unix)]
    fn send_signal_terminates_child() {
        use std::time::{Duration, Instant};
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn sleep");
        send_signal(child.id(), Signal::Term).expect("SIGTERM delivered");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().expect("try_wait").is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "child did not die on SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `wait_timeout_millis` saturates instead of truncating on overflow.
    #[test]
    fn wait_timeout_millis_covers_bounds() {
        assert_eq!(wait_timeout_millis(Duration::ZERO), 0);
        assert_eq!(wait_timeout_millis(Duration::from_millis(1500)), 1500);
        assert_eq!(
            wait_timeout_millis(Duration::from_secs(10_000_000)),
            u32::MAX
        );
    }

    /// unix: the process-group probe is true while the group has members
    /// (including a grandchild after the direct child exited) and flips to
    /// false once the whole group is gone.
    #[cfg(unix)]
    #[test]
    fn group_alive_tracks_direct_child_and_grandchild() {
        use std::os::unix::process::CommandExt;
        use std::time::{Duration, Instant};

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30 & exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .expect("spawn shell");
        let pgid = child.id();
        // Direct child exits immediately, leaving the grandchild in the group.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().expect("try_wait").is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "direct child did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            group_alive(pgid),
            "grandchild keeps the process group alive"
        );
        assert!(kill_group(pgid), "SIGKILL the whole group");
        let deadline = Instant::now() + Duration::from_secs(5);
        while group_alive(pgid) {
            assert!(Instant::now() < deadline, "group never became empty");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!group_alive(pgid));
        // An unrelated/nonexistent group is plainly dead.
        assert!(!group_alive(u32::MAX));
        assert!(!group_alive(0));
    }

    #[cfg(windows)]
    #[test]
    fn job_terminate_and_wait_empty_cleans_the_tree() {
        use std::time::Duration;
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn cmd");
        let job = JobHandle::attach(&child).expect("attach job");
        assert!(
            !job.wait_empty(Duration::from_millis(10)),
            "a live child keeps the job non-empty"
        );
        assert!(job.terminate(), "terminate the job");
        assert!(
            job.wait_empty(Duration::from_secs(5)),
            "the job becomes empty after termination"
        );
        let _ = child.wait();
    }
}
