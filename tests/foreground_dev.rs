//! `ak dev` integration tests (add-foreground-run task 5.2).
//!
//! Everything here runs the REAL binary as a child process — the foreground
//! runner owns signal handling, stdio and exit codes, which only exist across
//! a process boundary. No external network and no fixed ports are used; the
//! only listeners are ephemeral `127.0.0.1:0` sockets (the embedded dev
//! console included) owned by the test itself.
//!
//! `ak dev` refuses elevation by design, so on a root session every scenario
//! is skipped instead of failing (the e2e harness covers that path where
//! privilege escalation is available).

use appkeeper::DECLARATION_FILE;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::sync::{Arc, Mutex};

fn bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ak"))
}

/// Every ordinary `ak dev` test run disables the browser open; no test here
/// exercises launching a system browser, so nothing may call xdg-open.
fn no_open_args<'a>(args: &'a [&'a str]) -> Vec<&'a str> {
    let mut with = args.to_vec();
    if !with.iter().any(|a| *a == "--no-open" || *a == "--no-webui") {
        with.push("--no-open");
    }
    with
}

/// Is the current session elevated (root on unix, an administrator prompt on
/// Windows)? `ak dev` refuses to run there, so the whole suite skips.
fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim() == "0")
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        Command::new("net")
            .arg("session")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

/// A scratch directory holding one declaration and its captured streams.
struct Ws {
    root: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Ws {
        // The directory name doubles as the fallback identity of a declaration
        // without `[app] name`, so it has to be a valid app name.
        let raw = format!(
            "ak-dev-it-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let name: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Ws { root }
    }

    fn decl(&self, text: &str) -> PathBuf {
        let path = self.root.join(DECLARATION_FILE);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    /// Run `ak dev` to completion in this workspace.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(bin())
            .current_dir(&self.root)
            .arg("dev")
            .args(no_open_args(args))
            .stdin(Stdio::null())
            .output()
            .expect("run ak dev")
    }

    /// Start `ak dev` in the background with stdout/stderr captured to files.
    fn start(&self, args: &[&str]) -> Running {
        let out = std::fs::File::create(self.path("ak.out")).unwrap();
        let err = std::fs::File::create(self.path("ak.err")).unwrap();
        let child = Command::new(bin())
            .current_dir(&self.root)
            .arg("dev")
            .args(no_open_args(args))
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("spawn ak dev");
        Running { child }
    }

    fn wait_stream(&self, name: &str, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let text = self.read(name);
            if text.contains(needle) {
                return text;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for {needle:?} in {name}:\n{text}");
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A background `ak dev`; killed and reaped on drop so a failed assertion
/// cannot leak a child process.
struct Running {
    child: Child,
}

impl Running {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn wait(mut self) -> i32 {
        let status = self.child.wait().expect("wait ak dev");
        status.code().unwrap_or(-1)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn signal(pid: u32, sig: &str) {
    let ok = Command::new("kill")
        .args([format!("-{sig}"), pid.to_string()])
        .status()
        .expect("run kill")
        .success();
    assert!(ok, "kill -{sig} {pid} failed");
}

/// Extract the pid from the first `starting (pid N)` lifecycle line.
fn child_pid(stderr: &str) -> u32 {
    stderr
        .lines()
        .find_map(|line| {
            let rest = line.split("(pid ").nth(1)?;
            rest.trim_end_matches(')').parse().ok()
        })
        .expect("a starting (pid N) line")
}

/// Extract the pid digits immediately after `marker` (tolerates trailing
/// ANSI/CR/')' decorations in merged pty output).
fn pid_after(text: &str, marker: &str) -> Option<u32> {
    let (_, rest) = text.split_once(marker)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn skip_if_root() -> bool {
    if running_as_root() {
        eprintln!("skipping: `ak dev` refuses to run elevated");
        true
    } else {
        false
    }
}

/// `ak dev` spawned under a real pseudo-terminal (portable-pty), with
/// concurrent output capture, stdin writer and window resizing. Used by the
/// pty shape tests: terminal detection, stdin forwarding, SIGWINCH, Ctrl+C
/// signal forwarding and whole-tree reclamation.
#[cfg(unix)]
struct PtyAk {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Option<Box<dyn Write + Send>>,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<std::thread::JoinHandle<()>>,
    exited: Option<u32>,
}

#[cfg(unix)]
impl PtyAk {
    fn spawn(ws: &Ws, args: &[&str], rows: u16, cols: u16) -> PtyAk {
        let pty = portable_pty::native_pty_system();
        let pair = pty
            .openpty(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut cmd = portable_pty::CommandBuilder::new(bin());
        cmd.arg("dev");
        for arg in no_open_args(args) {
            cmd.arg(arg);
        }
        cmd.cwd(&ws.root);
        cmd.env("TERM", "xterm-256color");
        let child = pair
            .slave
            .spawn_command(cmd)
            .expect("spawn ak dev under pty");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = pair.master.take_writer().expect("pty writer");
        let output = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&output);
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&buf[..n]),
                }
            }
        });
        PtyAk {
            child,
            master: pair.master,
            writer: Some(writer),
            output,
            reader: Some(thread),
            exited: None,
        }
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn wait_for(&mut self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let text = self.output();
            if text.contains(needle) {
                return text;
            }
            if Instant::now() > deadline {
                panic!(
                    "timed out waiting for {needle:?} in pty output:
{text}"
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let writer = self.writer.as_mut().expect("pty writer open");
        writer.write_all(bytes).expect("write pty stdin");
        writer.flush().expect("flush pty stdin");
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.master
            .resize(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize pty");
    }

    fn wait_exit(&mut self, timeout: Duration) -> u32 {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait ak dev") {
                self.exited = Some(status.exit_code());
                // Drain the pty master to EOF so all lifecycle/output bytes are
                // in the buffer before the assertion reads it.
                if let Some(thread) = self.reader.take() {
                    let _ = thread.join();
                }
                return status.exit_code();
            }
            if Instant::now() > deadline {
                let text = self.output();
                self.kill();
                panic!(
                    "ak dev did not exit within {timeout:?}; output:
{text}"
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn kill(&mut self) {
        if self.exited.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = Some(u32::MAX);
        }
    }
}

#[cfg(unix)]
impl Drop for PtyAk {
    fn drop(&mut self) {
        self.kill();
        self.writer.take();
        if let Some(thread) = self.reader.take() {
            let _ = thread.join();
        }
    }
}

// -- output and lifecycle ------------------------------------------------------

/// Single program with the console on (default): stdout/stderr are captured
/// and echoed raw (no prefix), lifecycle events go to stderr, and the child's
/// exit code is passed through.
#[test]
fn single_program_passthrough_and_exit_code() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("single");
    ws.decl(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo api-out; echo api-err >&2; sleep 0.2; exit 3\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(3), "single passthrough of exit 3");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stdout.trim(),
        "api-out",
        "no prefix, no lifecycle on stdout"
    );
    assert!(
        stderr.contains("api-err"),
        "child stderr inherited: {stderr}"
    );
    assert!(stderr.contains("[api] starting"), "{stderr}");
    assert!(stderr.contains("[api] exited"), "{stderr}");
    assert!(
        !stderr.contains("[api] api-"),
        "lifecycle events are not output lines: {stderr}"
    );
}

/// Multi program: both streams are line-forwarded with `[<name>] ` prefixes,
/// and a partial final line is flushed at exit.
#[test]
fn multi_program_lines_are_prefixed() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("multi");
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo web-line; sleep 0.3\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n\
         \n\
         [program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo api-line; printf api-partial; sleep 0.3\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("[web] web-line"), "{stdout}");
    assert!(stdout.contains("[api] api-line"), "{stdout}");
    assert!(
        stdout.contains("[api] api-partial"),
        "a trailing line without a newline is flushed: {stdout}"
    );
    // Every stdout line carries exactly one known prefix.
    for line in stdout.lines() {
        assert!(
            line.starts_with("[web] ") || line.starts_with("[api] "),
            "unprefixed line: {line:?}"
        );
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("[web] running"), "{stderr}");
    assert!(
        !stderr.contains("[web] web-line"),
        "program stdout must not appear on stderr: {stderr}"
    );
}

// -- ordering ------------------------------------------------------------------

/// `depends_on` gates startup: the dependent only starts after the dependency
/// reaches `running`, and an absent `restart` field (built-in `no`) still
/// starts the program.
#[test]
fn dependency_ordering_and_default_restart_still_starts() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("order");
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo web-start; sleep 0.35; echo web-end\"]\n\
         startsecs = 0.1\n\
         \n\
         [program.worker]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo worker-start; sleep 0.1\"]\n\
         startsecs = 0.1\n\
         depends_on = [\"web\"]\n",
    );
    let out = ws.run(&[]);
    // No `restart` field anywhere: the built-in `no` must not skip startup.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let web = stdout.find("[web] web-start").expect(&stdout);
    let worker = stdout.find("[worker] worker-start").expect(&stdout);
    assert!(web < worker, "web must start before worker:\n{stdout}");
}

// -- restart policies ----------------------------------------------------------

/// Poll `ak.out` until `needle` appears `count` times, then shut down.
fn assert_restarts(decl: &str, tag: &str, needle: &str, count: usize) {
    let ws = Ws::new(tag);
    ws.decl(decl);
    let running = ws.start(&[]);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if ws.read("ak.out").matches(needle).count() >= count {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no {} x{count} in {:?}: {:?}",
            needle,
            ws.read("ak.out"),
            ws.read("ak.err")
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    // Let the loop settle, then shut down through the normal signal path.
    signal(running.pid(), "TERM");
    let code = running.wait();
    assert_eq!(code, 130, "signal shutdown: {:?}", ws.read("ak.err"));
}

#[test]
fn restart_always_restarts_after_clean_exit() {
    if skip_if_root() {
        return;
    }
    assert_restarts(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"sleep 0.12; echo run; exit 0\"]\n\
         startsecs = 0.0\n\
         restart = \"always\"\n\
         restart_backoff = 0.05\n",
        "always",
        "run",
        2,
    );
}

#[test]
fn restart_unless_stopped_behaves_as_always() {
    if skip_if_root() {
        return;
    }
    assert_restarts(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"sleep 0.12; echo run; exit 0\"]\n\
         startsecs = 0.0\n\
         restart = \"unless-stopped\"\n\
         restart_backoff = 0.05\n",
        "unless",
        "run",
        2,
    );
}

#[test]
fn restart_on_failure_restarts_an_unexpected_code() {
    if skip_if_root() {
        return;
    }
    assert_restarts(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"sleep 0.12; echo run; exit 3\"]\n\
         startsecs = 0.0\n\
         restart = \"on-failure\"\n\
         restart_backoff = 0.05\n",
        "on-failure",
        "run",
        2,
    );
}

/// `restart = "no"` exits after a single run; `on-failure` with an expected
/// code 0 also does not restart.
#[test]
fn restart_no_and_expected_on_failure_do_not_restart() {
    if skip_if_root() {
        return;
    }
    for (tag, restart) in [("no", "no"), ("expected", "on-failure")] {
        let ws = Ws::new(tag);
        ws.decl(&format!(
            "[program.api]\ncommand = \"sh\"\n\
             args = [\"-c\", \"sleep 0.15; echo once; exit 0\"]\n\
             startsecs = 0.0\nrestart = \"{restart}\"\nrestart_backoff = 0.05\n"
        ));
        let out = ws.run(&[]);
        assert_eq!(out.status.code(), Some(0), "{tag}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).matches("once").count(),
            1,
            "{tag}: no restart expected"
        );
    }
}

// -- health --------------------------------------------------------------------

/// A health check that never succeeds marks the program unhealthy and, with
/// `restart_on_unhealthy = true`, restarts it through the same state machine.
#[test]
fn unhealthy_program_is_restarted() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("health");
    ws.decl(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo tick; sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n\
         health_check = \"false\"\n\
         health_interval = 1.0\n\
         health_timeout = 1.0\n\
         health_retries = 1\n\
         restart_on_unhealthy = true\n",
    );
    let running = ws.start(&[]);
    ws.wait_stream(
        "ak.err",
        "[api] restarting (unhealthy)",
        Duration::from_secs(10),
    );
    let err = ws.read("ak.err");
    assert!(err.contains("[api] unhealthy"), "{err}");
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130);
}

// -- signals -------------------------------------------------------------------

/// SIGTERM stops every program in reverse start order and exits 130.
#[cfg(unix)]
#[test]
fn sigterm_stops_in_reverse_start_order() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("sigterm");
    ws.decl(
        "[program.web]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         \n[program.worker]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         depends_on = [\"web\"]\n",
    );
    let running = ws.start(&[]);
    ws.wait_stream("ak.err", "[worker] running", Duration::from_secs(5));
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130);
    let err = ws.read("ak.err");
    let worker = err.find("[worker] stopping").expect(&err);
    let web = err.find("[web] stopping").expect(&err);
    assert!(worker < web, "reverse start order:\n{err}");
}

/// SIGINT (Ctrl+C) follows the same reverse-order shutdown and exit 130.
#[cfg(unix)]
#[test]
fn sigint_stops_in_reverse_start_order() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("sigint");
    ws.decl(
        "[program.web]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         \n[program.worker]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         depends_on = [\"web\"]\n",
    );
    let running = ws.start(&[]);
    ws.wait_stream("ak.err", "[worker] running", Duration::from_secs(5));
    signal(running.pid(), "INT");
    assert_eq!(running.wait(), 130);
    let err = ws.read("ak.err");
    let worker = err.find("[worker] stopping").expect(&err);
    let web = err.find("[web] stopping").expect(&err);
    assert!(worker < web, "reverse start order:\n{err}");
}

/// Repeated termination signals during shutdown are idempotent: each program
/// is stopped exactly once and the exit code stays 130.
#[cfg(unix)]
#[test]
fn repeated_signals_are_idempotent() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("idempotent");
    ws.decl(
        "[program.web]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         stop_timeout = 5.0\n",
    );
    let running = ws.start(&[]);
    ws.wait_stream("ak.err", "[web] running", Duration::from_secs(5));
    signal(running.pid(), "TERM");
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130);
    let err = ws.read("ak.err");
    assert_eq!(
        err.matches("[web] stopping").count(),
        1,
        "the shutdown must not restart:\n{err}"
    );
}

/// A program that ignores SIGTERM is force-killed after `stop_timeout`.
#[cfg(unix)]
#[test]
fn ignores_sigterm_then_force_killed() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("kill");
    ws.decl(
        "[program.stubborn]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"trap '' TERM; echo ready; exec sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n\
         stop_timeout = 0.3\n",
    );
    let running = ws.start(&[]);
    let err = ws.wait_stream("ak.err", "starting (pid", Duration::from_secs(5));
    let pid = child_pid(&err);
    ws.wait_stream("ak.out", "ready", Duration::from_secs(5));
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130);
    // The child must be gone: `kill -0` fails after the forced kill.
    let alive = Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(!alive, "child {pid} survived the stop_timeout kill");
}

/// SIGKILL of the single child is reported as 128+9 = 137 (design D7).
#[cfg(unix)]
#[test]
fn single_program_killed_by_signal_passes_137() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("kill9");
    ws.decl("[program.api]\ncommand = \"sleep 30\"\nstartsecs = 0.2\nrestart = \"no\"\n");
    let running = ws.start(&[]);
    let err = ws.wait_stream("ak.err", "[api] running", Duration::from_secs(5));
    let pid = child_pid(&err);
    signal(pid, "KILL");
    assert_eq!(running.wait(), 137);
}

/// Whole process group (negative pid) liveness probe via `kill -0`.
#[cfg(unix)]
fn process_group_alive(pgid: u32) -> bool {
    Command::new("kill")
        .args(["-0", "--", &format!("-{pgid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn single_pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Extract the pid following `key` in the accumulated output.
#[cfg(unix)]
fn keyed_pid(text: &str, key: &str) -> u32 {
    text.split_once(key)
        .and_then(|(_, rest)| {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        })
        .unwrap_or_else(|| panic!("pid after {key:?} in output:\n{text}"))
}

/// Single program under a pty: the child gets the pty size, stdin bytes are
/// forwarded to the program, and resizing the outer terminal (SIGWINCH) is
/// forwarded as a pty resize visible to `stty size`. Single default writes
/// nothing to disk.
#[cfg(unix)]
#[test]
fn pty_single_program_forwards_stdin_size_and_resize() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("pty-io");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"if [ -t 0 ] && [ -t 1 ]; then echo tty=1; fi; stty size; read line; echo got:$line; i=0; while [ $i -lt 120 ]; do echo size:$(stty size); sleep 0.05; i=$((i+1)); done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let mut run = PtyAk::spawn(&ws, &["--no-open"], 30, 100);
    let out = run.wait_for("30 100", Duration::from_secs(10));
    assert!(out.contains("tty=1"), "child sees a tty: {out:?}");
    run.send(b"hello-pty\n");
    run.wait_for("got:hello-pty", Duration::from_secs(5));
    run.resize(41, 120);
    run.wait_for("size:41 120", Duration::from_secs(8));
    assert_eq!(
        run.wait_exit(Duration::from_secs(10)),
        0,
        "{}",
        run.output()
    );
    assert!(
        !ws.path(".appkeeper").exists(),
        "pty single default writes no log files"
    );
}

/// Ctrl+C on the pty is forwarded as SIGINT to the live program group before
/// shutdown: a program that ignores TERM but handles INT observes the INT and
/// `ak dev` exits 130.
#[cfg(unix)]
#[test]
fn pty_ctrl_c_forwards_sigint_to_program_group() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("pty-ctrlc");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"trap '' TERM; trap 'echo handled-int; exit 5' INT; echo ready; while :; do sleep 0.05; done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nstop_timeout = 3.0\n",
    );
    let mut run = PtyAk::spawn(&ws, &["--no-open"], 24, 80);
    run.wait_for("ready", Duration::from_secs(10));
    let started = Instant::now();
    run.send(b"\x03");
    assert_eq!(
        run.wait_exit(Duration::from_secs(10)),
        130,
        "{}",
        run.output()
    );
    assert!(
        run.output().contains("handled-int"),
        "SIGINT reached the program group before shutdown:\n{}",
        run.output()
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the child handled INT instead of hitting stop_timeout"
    );
}

/// A stubborn tree (direct child and grandchild ignoring INT and TERM) is
/// force-killed after `stop_timeout`; `ak dev` exits 130 only once the whole
/// process group is empty, with no surviving descendants.
#[cfg(unix)]
#[test]
fn pty_stubborn_tree_is_force_killed_before_130() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("pty-tree-kill");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"trap '' INT TERM; (trap '' INT TERM; sleep 30) & echo grandchild:$!; while :; do sleep 0.05; done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nstop_timeout = 0.5\n",
    );
    let mut run = PtyAk::spawn(&ws, &["-v", "--no-open"], 24, 80);
    let out = run.wait_for("grandchild:", Duration::from_secs(10));
    let grandchild = keyed_pid(&out, "grandchild:");
    let started = Instant::now();
    run.send(b"\x03");
    assert_eq!(
        run.wait_exit(Duration::from_secs(10)),
        130,
        "{}",
        run.output()
    );
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "must wait the stop_timeout grace before forcing"
    );
    assert!(
        !single_pid_alive(grandchild),
        "grandchild {grandchild} survived the forced kill"
    );
    let all = run.output();
    let err = all.clone();
    let direct = pid_after(&all, "[api] starting (pid ").expect("starting pid in pty output");
    assert!(
        !process_group_alive(direct),
        "process group {direct} still has members after ak exited 130"
    );
    assert!(
        all.contains("killing process group"),
        "forced kill was logged:\n{all}\n{err}"
    );
}

/// Natural exit of the direct child cleans residual grandchildren (TERM
/// grace, then force kill) before the run is reported finished.
#[cfg(unix)]
#[test]
fn pty_natural_exit_cleans_residual_descendants() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("pty-natural-clean");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"(trap '' INT TERM; sleep 30) & echo grandchild:$!; echo direct-done; exit 0\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nstop_timeout = 0.4\n",
    );
    let mut run = PtyAk::spawn(&ws, &["--no-open"], 24, 80);
    let out = run.wait_for("grandchild:", Duration::from_secs(10));
    let grandchild = keyed_pid(&out, "grandchild:");
    assert_eq!(
        run.wait_exit(Duration::from_secs(10)),
        0,
        "{}",
        run.output()
    );
    assert!(
        !single_pid_alive(grandchild),
        "residual grandchild {grandchild} was left alive after natural exit"
    );
    let all = run.output();
    let direct = pid_after(&all, "[api] starting (pid ").expect("starting pid in pty output");
    assert!(
        !process_group_alive(direct),
        "process group {direct} still has members after natural exit"
    );
}

/// Multi-program shutdown stops whole trees in reverse start order; each
/// program's stubborn grandchild is force-killed with its group and the run
/// exits 130.
#[cfg(unix)]
#[test]
fn multi_program_sigterm_reaps_grandchildren_in_reverse_order() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("multi-tree");
    ws.decl(
        "[program.web]\ncommand = \"sh\"\n\
         args = [\"-c\", \"(trap '' INT TERM; sleep 30) & echo web-ready:$!; while :; do sleep 0.05; done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nstop_timeout = 0.4\n\
         \n[program.worker]\ncommand = \"sh\"\n\
         args = [\"-c\", \"(trap '' INT TERM; sleep 30) & echo worker-ready:$!; while :; do sleep 0.05; done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nstop_timeout = 0.4\n\
         depends_on = [\"web\"]\n",
    );
    let running = ws.start(&[]);
    let out = ws.wait_stream("ak.out", "worker-ready:", Duration::from_secs(10));
    let web_grandchild = keyed_pid(&out, "web-ready:");
    let worker_grandchild = keyed_pid(&out, "worker-ready:");
    let err = ws.wait_stream("ak.err", "[worker] starting (pid ", Duration::from_secs(5));
    let web_pid = pid_after(&err, "[web] starting (pid ").expect("web starting pid");
    let worker_pid = pid_after(&err, "[worker] starting (pid ").expect("worker starting pid");
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
    let err = ws.read("ak.err");
    let worker_stop = err.find("[worker] stopping").expect(&err);
    let web_stop = err.find("[web] stopping").expect(&err);
    assert!(worker_stop < web_stop, "reverse start order:\n{err}");
    for (label, grandchild, direct) in [
        ("web", web_grandchild, web_pid),
        ("worker", worker_grandchild, worker_pid),
    ] {
        assert!(
            !single_pid_alive(grandchild),
            "{label} grandchild {grandchild} survived"
        );
        assert!(
            !process_group_alive(direct),
            "{label} process group {direct} still has members"
        );
    }
}

// -- exit-code matrix ----------------------------------------------------------

#[test]
fn config_and_usage_errors_exit_2() {
    if skip_if_root() {
        return;
    }
    // Missing declaration.
    let ws = Ws::new("missing");
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(DECLARATION_FILE),
        "the error names the searched path: {out:?}"
    );

    // Unknown dependency.
    let ws = Ws::new("unknown-dep");
    ws.decl("[program.api]\ncommand = \"sh\"\ndepends_on = [\"other\"]\n");
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("other"),
        "{out:?}"
    );

    // Unknown flags (usage error).
    let ws = Ws::new("bad-flag");
    ws.decl("[program.api]\ncommand = \"sh\"\n");
    let out = ws.run(&["--restart", "always"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// A fail-to-spawn reason is visible without any flag: both the retry line
/// and the fatal line carry it, and no child ever ran (task 1.1).
#[test]
fn spawn_failure_reason_is_visible_by_default() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("spawn-error");
    let missing = ws.path("no-such-dir");
    ws.decl(&format!(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo never\"]\n\
         work_dir = \"{}\"\n\
         startsecs = 0.5\n\
         startretries = 1\n\
         restart_backoff = 0.05\n",
        missing.display()
    ));
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let reason = stderr
        .lines()
        .find_map(|line| {
            line.split_once("[api] restarting (")
                .map(|(_, rest)| rest.strip_suffix(')').unwrap_or(rest).to_string())
        })
        .expect("a restarting line with its reason");
    assert!(reason.starts_with("spawn error:"), "{stderr}");
    let fatal = stderr
        .lines()
        .find(|line| line.contains("[api] fatal"))
        .expect("a fatal line");
    assert!(
        fatal.contains(&reason),
        "the fatal line repeats the last reason: {stderr}"
    );
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("never"),
        "a failed spawn has no child output: {out:?}"
    );
}

/// An exit before `startsecs` names the exit code on the retry line and still
/// ends in exit code 1 (task 1.1).
#[test]
fn quick_exit_reports_exit_code() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("quick-exit");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"exit 3\"]\n\
         startsecs = 0.5\nstartretries = 1\nrestart_backoff = 0.05\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[api] restarting (exit code 3)"),
        "the retry line names the exit code: {stderr}"
    );
    assert!(stderr.contains("[api] fatal"), "{stderr}");
}

/// A child killed before `startsecs` names the signal instead of an exit code,
/// and the fatal line repeats the same cause (task 1.1).
#[cfg(unix)]
#[test]
fn killed_before_startsecs_reports_signal() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("quick-signal");
    ws.decl(
        // `$$$$` renders to `$$` (declaration escaping), so the shell kills
        // itself.
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"kill -9 $$$$\"]\n\
         startsecs = 0.5\nstartretries = 1\nrestart_backoff = 0.05\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[api] restarting (signal 9)"),
        "the retry line names the signal: {stderr}"
    );
    assert!(
        stderr.contains("[api] fatal:") && stderr.contains("(signal 9)"),
        "the fatal line repeats the last cause: {stderr}"
    );
}

/// A dependent made fatal by an unavailable dependency keeps the dependency
/// reason and does not append the failed spawn's cause a second time (task 1.2).
#[test]
fn dependency_fatal_does_not_repeat_the_cause() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dependency-fatal");
    let missing = ws.path("no-such-dir");
    ws.decl(&format!(
        "[program.api]\ncommand = \"sh\"\nwork_dir = \"{}\"\n\
         startsecs = 0.5\nstartretries = 0\n\n\
         [program.worker]\ncommand = \"sh\"\nargs = [\"-c\", \"echo worker\"]\n\
         startsecs = 0.0\nrestart = \"no\"\ndepends_on = [\"api\"]\n",
        missing.display()
    ));
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find(|line| line.contains("[worker] fatal:"))
        .unwrap_or_else(|| panic!("a worker fatal line: {stderr}"));
    assert!(
        line.contains("dependencies unavailable: api"),
        "the dependency reason is kept: {line}"
    );
    assert!(
        !line.contains("spawn error"),
        "the dependency's spawn cause is not repeated: {line}"
    );
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("worker"),
        "the dependent never started: {out:?}"
    );
}

/// `-v` turns on the internal info lifecycle logs, leaves the child's output
/// alone, and writes nothing to disk (task 2.1).
#[test]
fn verbose_flag_enables_lifecycle_logs_without_side_effects() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("verbose");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"echo child-out\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let out = ws.run(&["-v"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("program[api] starting (pid"),
        "-v enables the internal info log: {stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "child-out");
    let entries: Vec<_> = std::fs::read_dir(&ws.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, [DECLARATION_FILE], "no log file was created");
}

/// `-vv` adds the debug spawn plan — command, args and the resolved work_dir —
/// and never logs the declared env (task 2.2).
#[test]
fn double_verbose_prints_the_spawn_plan_without_env() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("verbose-spawn-plan");
    let sub = ws.path("sub");
    std::fs::create_dir_all(&sub).unwrap();
    ws.decl(&format!(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"true\"]\n\
         work_dir = \"{}/sub\"\nstartsecs = 0.0\nrestart = \"no\"\n\n\
         [program.api.env]\nTOKEN = \"super-secret-value\"\n",
        ws.root.display()
    ));
    let out = ws.run(&["-vv"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("spawn plan:"), "{stderr}");
    assert!(stderr.contains("command="), "{stderr}");
    assert!(stderr.contains("args="), "{stderr}");
    assert!(
        stderr.contains(&format!("work_dir={}", sub.display())),
        "the resolved work_dir is shown: {stderr}"
    );
    assert!(
        !stderr.contains("super-secret-value"),
        "env values must never be logged: {stderr}"
    );
}

/// `RUST_LOG` alone enables the logs, and its filter wins over `-v` (task 2.1).
#[test]
fn rust_log_enables_logs_and_overrides_verbose() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("rust-log");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"true\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let run_with = |args: &[&str], filter: &str| {
        Command::new(bin())
            .current_dir(&ws.root)
            .arg("dev")
            .args(no_open_args(args))
            .env("RUST_LOG", filter)
            .stdin(Stdio::null())
            .output()
            .expect("run ak dev")
    };
    let out = run_with(&[], "debug");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("spawn plan:"),
        "RUST_LOG=debug works without -v: {stderr}"
    );
    let out = run_with(&["-vv"], "warn");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("spawn plan:"),
        "the RUST_LOG filter wins over -vv"
    );
}

/// The `-v` filter is not written into the process environment, so children
/// do not inherit it (task 2.1).
#[test]
fn verbose_does_not_leak_rust_log_into_the_child_environment() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("verbose-env");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo RUST_LOG=$${RUST_LOG-unset}\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let out = Command::new(bin())
        .current_dir(&ws.root)
        .arg("dev")
        .arg("--no-open")
        .arg("-v")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .output()
        .expect("run ak dev");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("RUST_LOG=unset"),
        "-v must not inject RUST_LOG into the child: {out:?}"
    );
}

/// Multi program: all expected codes → 0, any unexpected code → 1, fatal → 1,
/// and the passthrough-only code 3 never leaks into the multi summary.
#[test]
fn multi_program_exit_matrix() {
    if skip_if_root() {
        return;
    }
    let cases: [(&str, &str, &str, i32); 3] = [
        ("ok", "0", "0", 0),
        ("mixed", "1", "0", 1),
        ("three", "3", "0", 1),
    ];
    for (tag, web_code, api_code, want) in cases {
        let ws = Ws::new(tag);
        ws.decl(&format!(
            "[program.web]\ncommand = \"sh\"\n\
             args = [\"-c\", \"sleep 0.15; exit {web_code}\"]\n\
             startsecs = 0.0\nrestart = \"no\"\nexit_codes = [0]\n\
             \n[program.api]\ncommand = \"sh\"\n\
             args = [\"-c\", \"sleep 0.15; exit {api_code}\"]\n\
             startsecs = 0.0\nrestart = \"no\"\nexit_codes = [0]\n"
        ));
        let out = ws.run(&[]);
        assert_eq!(out.status.code(), Some(want), "{tag}: {out:?}");
        assert_ne!(out.status.code(), Some(3), "the multi summary is never 3");
    }
}

/// A start-retry exhaustion becomes fatal: exit 1 (single or multi).
#[test]
fn fatal_exits_1() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("fatal");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"exit 1\"]\n\
         startsecs = 0.5\nstartretries = 1\nrestart_backoff = 0.05\nrestart = \"no\"\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("[api] fatal"),
        "{out:?}"
    );
}

/// A fatal program and a dependent it never let start both converge on the
/// same shutdown: the rest is stopped in reverse start order and the exit
/// code is 1 (task 2.6).
#[test]
fn fatal_stops_the_rest_and_fails_dependents() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("fatal-rest");
    ws.decl(
        "[program.sidecar]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n\
         \n[program.web]\ncommand = \"sh\"\nargs = [\"-c\", \"exit 1\"]\nstartsecs = 0.5\nstartretries = 0\nrestart_backoff = 0.05\nrestart = \"no\"\n\
         \n[program.worker]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\ndepends_on = [\"web\"]\n",
    );
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("[web] fatal"), "{stderr}");
    assert!(
        stderr.contains("[worker] fatal") && stderr.contains("dependencies unavailable"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("[worker] starting"),
        "the dependent never starts: {stderr}"
    );
    assert!(
        stderr.contains("[sidecar] stopping"),
        "reverse stop: {stderr}"
    );
}

/// No declaration needs a daemon: the run works with no socket present and
/// writes nothing into the declaration directory or `app_dir` / `state_dir` /
/// `log_dir` — including the default captured (console-on) path.
#[test]
fn no_daemon_and_zero_disk_writes() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("zero");
    for d in ["apps", "state", "logs"] {
        std::fs::create_dir_all(ws.path(d)).unwrap();
    }
    let cfg = ws.path("daemon.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\napp_dir = \"{}\"\nstate_dir = \"{}\"\nlog_dir = \"{}\"\n\
             socket = \"{}\"\n\n[app-default]\nstartsecs = 0.0\n",
            ws.path("apps").display(),
            ws.path("state").display(),
            ws.path("logs").display(),
            ws.path("ak.sock").display()
        ),
    )
    .unwrap();
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"echo hi; sleep 0.15\"]\n\
         restart = \"no\"\n",
    );
    let snapshot = || -> Vec<String> {
        let mut v = Vec::new();
        let mut stack = vec![ws.root.clone()];
        while let Some(p) = stack.pop() {
            for entry in std::fs::read_dir(&p).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path.clone());
                }
                v.push(path.display().to_string());
            }
        }
        v.sort();
        v
    };
    let before = snapshot();
    let out = ws.run(&["-c", cfg.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        !ws.path("ak.sock").exists(),
        "ak dev must not create the control endpoint"
    );
    assert_eq!(
        before,
        snapshot(),
        "zero writes in the declaration dir and app/state/log dirs"
    );
}

/// The default captured path plus a program restart still writes nothing:
/// the run's own capture files are part of the baseline, and stopping after
/// at least one restart leaves every path unchanged.
#[cfg(unix)]
#[test]
fn capture_and_restart_path_write_nothing() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("zero-restart");
    for d in ["apps", "state", "logs"] {
        std::fs::create_dir_all(ws.path(d)).unwrap();
    }
    let cfg = ws.path("daemon.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\napp_dir = \"{}\"\nstate_dir = \"{}\"\nlog_dir = \"{}\"\n\
             socket = \"{}\"\n\n[app-default]\nstartsecs = 0.0\n",
            ws.path("apps").display(),
            ws.path("state").display(),
            ws.path("logs").display(),
            ws.path("ak.sock").display()
        ),
    )
    .unwrap();
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo tick; sleep 0.05; exit 0\"]\n\
         startsecs = 0.0\nrestart = \"always\"\nrestart_backoff = 0.05\n",
    );
    // The test's own capture files pre-exist, so the baseline includes them.
    std::fs::File::create(ws.path("ak.out")).unwrap();
    std::fs::File::create(ws.path("ak.err")).unwrap();
    let snapshot = || -> Vec<String> {
        let mut v = Vec::new();
        let mut stack = vec![ws.root.clone()];
        while let Some(p) = stack.pop() {
            for entry in std::fs::read_dir(&p).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path.clone());
                }
                v.push(path.display().to_string());
            }
        }
        v.sort();
        v
    };
    let before = snapshot();
    let running = ws.start(&["-c", cfg.to_str().unwrap()]);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if ws.read("ak.out").matches("tick").count() >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no restart output: {:?} / {:?}",
            ws.read("ak.out"),
            ws.read("ak.err")
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
    assert_eq!(
        before,
        snapshot(),
        "zero writes across the captured run and its restarts"
    );
}

/// `-f` names any file and `-e` substitutes placeholders in memory only.
#[test]
fn file_flag_and_env_substitution() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("env");
    let decl = ws.path("dev.toml");
    std::fs::write(
        &decl,
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo PORT=${PORT}; echo MODE=${MODE:-dev}; echo 'HOME=${HOME}'\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let out = ws.run(&["-f", decl.to_str().unwrap(), "-e", "PORT=8080"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("PORT=8080"), "{stdout}");
    assert!(stdout.contains("MODE=dev"), "{stdout}");
    assert!(
        stdout.contains("HOME=${HOME}"),
        "unknown stays verbatim: {stdout}"
    );
    // Nothing was persisted next to the declaration.
    let entries: Vec<_> = std::fs::read_dir(&ws.root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1, "only dev.toml remains: {entries:?}");
}

/// The three built-in declaration variables (add-declaration-builtin-vars):
/// `${CURDIR}` is the declaration file's directory (not the process cwd),
/// `${PWD}` the invoking cwd (a different directory here) and `${USER}` the
/// caller; `$${USER}` stays literal for the program's shell.
#[test]
fn builtin_vars_curdir_pwd_user() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("builtin");
    let shop = ws.path("shop");
    std::fs::create_dir_all(&shop).unwrap();
    let script = shop.join("run.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"cwd=$(pwd -P)\"\necho \"owner=$OWNER\"\necho \"escaped=$ESCAPED\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let decl = shop.join("dev.toml");
    std::fs::write(
        &decl,
        "[program.api]\n\
         command = \"${CURDIR}/run.sh\"\n\
         work_dir = \"${PWD}\"\n\
         startsecs = 0.0\n\
         restart = \"no\"\n\
         \n\
         [program.api.env]\n\
         OWNER = \"${USER}\"\n\
         ESCAPED = \"$${USER}\"\n",
    )
    .unwrap();
    // A cwd distinct from the declaration directory: `${PWD}` must be the
    // caller's, `${CURDIR}` the file's.
    let caller_cwd = ws.path("caller-cwd");
    std::fs::create_dir_all(&caller_cwd).unwrap();
    let out = Command::new(bin())
        .current_dir(&caller_cwd)
        .arg("dev")
        .arg("--no-open")
        .args(["-f", decl.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let want_cwd = std::fs::canonicalize(&caller_cwd).unwrap();
    assert!(
        stdout.contains(&format!("cwd={}", want_cwd.display())),
        "work_dir = ${{PWD}} is the caller cwd ({}): {stdout}",
        want_cwd.display()
    );
    let want_user = ["USER", "LOGNAME"]
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
        .expect("the test session has a user name");
    assert!(
        stdout.contains(&format!("owner={want_user}")),
        "${{USER}} is the caller ({want_user}): {stdout}"
    );
    assert!(
        stdout.contains("escaped=${USER}"),
        "$$ escaping keeps the literal for the program: {stdout}"
    );
}

/// `-e CURDIR=<other>` beats the built-in default (`-e` 覆盖内置变量). The
/// declaration directory deliberately has no `web.sh`, so the built-in value
/// could not have started anything: only the explicit value resolves.
#[test]
fn env_flag_overrides_the_builtin_curdir() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("builtin-override");
    let shop = ws.path("shop");
    std::fs::create_dir_all(&shop).unwrap();
    let alt = ws.path("alt");
    std::fs::create_dir_all(&alt).unwrap();
    let script = alt.join("web.sh");
    std::fs::write(&script, "#!/bin/sh\necho \"override=yes\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let decl = shop.join("dev.toml");
    std::fs::write(
        &decl,
        "[program.api]\ncommand = \"${CURDIR}/web.sh\"\nstartsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let explicit = format!("CURDIR={}", alt.display());
    let out = ws.run(&["-f", decl.to_str().unwrap(), "-e", &explicit]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("override=yes"),
        "the explicit -e value wins over the built-in: {stdout}"
    );
}

/// No user name in the environment means `${USER}` is NOT injected: it
/// reaches the program verbatim (取不到时不注入), never as an empty value.
#[cfg(unix)]
#[test]
fn builtin_user_is_omitted_when_the_environment_has_none() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("builtin-nouser");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"echo owner=$OWNER\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\n\
         [program.api.env]\nOWNER = \"${USER}\"\n",
    );
    let out = Command::new(bin())
        .current_dir(&ws.root)
        .arg("dev")
        .arg("--no-open")
        .env_remove("USER")
        .env_remove("LOGNAME")
        .stdin(Stdio::null())
        .output()
        .expect("run ak dev");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("owner=${USER}"),
        "an unavailable user keeps the placeholder verbatim: {stdout}"
    );
}

/// A declared `[app] name` that differs from the directory name runs
/// normally; the name is never compared with the directory.
#[test]
fn declared_name_may_differ_from_directory() {
    if skip_if_root() {
        return;
    }
    let parent = Ws::new("name-parent");
    let root = parent.path("shop-dev");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join(DECLARATION_FILE),
        "[app]\nname = \"shop\"\n\n[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo ok\"]\nstartsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let out = Command::new(bin())
        .current_dir(&root)
        .arg("dev")
        .arg("--no-open")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
}

/// Single program under a real pseudo-terminal: `ak dev`'s stdin and stdout
/// are both TTYs, so `DevSingle` uses a pty — with the console on (default)
/// and with `--no-webui` alike. The child detects TTYs, output is echoed raw
/// without a prefix, and the default still writes nothing to disk. Linux-only:
/// the harness rides util-linux `script`.
#[cfg(target_os = "linux")]
#[test]
fn single_program_uses_pty_when_ak_stdio_is_a_terminal() {
    if skip_if_root() {
        return;
    }
    if Command::new("script")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| !s.success())
        .unwrap_or(true)
    {
        eprintln!("skipping: util-linux `script` is unavailable");
        return;
    }
    let ws = Ws::new("tty");
    let decl = ws.path("tty.toml");
    std::fs::write(
        &decl,
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"if [ -t 0 ] && [ -t 1 ]; then echo isatty=1; else echo isatty=0; fi; echo visible-line; sleep 0.1\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let run = |extra: &str| -> Output {
        let cmd = if extra.is_empty() {
            format!("{} dev -f {} --no-open", bin().display(), decl.display())
        } else {
            format!(
                "{} dev -f {} {} --no-open",
                bin().display(),
                decl.display(),
                extra
            )
        };
        Command::new("script")
            .args(["-q", "-e", "-c", &cmd, "/dev/null"])
            .stdin(Stdio::null())
            .output()
            .expect("run script")
    };
    for (label, extra) in [("default", ""), ("--no-webui", "--no-webui")] {
        let out = run(extra);
        assert_eq!(out.status.code(), Some(0), "{label}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("isatty=1") && !stdout.contains("isatty=0"),
            "{label}: terminal shape uses a pty for the child: {stdout:?} / {out:?}"
        );
        assert!(
            stdout.lines().any(|l| l.trim() == "visible-line"),
            "{label}: program output is echoed raw without a prefix: {stdout:?}"
        );
        assert!(
            !ws.path(".appkeeper").exists(),
            "{label}: default dev writes nothing to disk"
        );
    }
}

/// Terminal shape: `ak dev` switches its own terminal to non-canonical,
/// no-echo mode while keeping ISIG (Ctrl+C still reaches `ak dev`), and
/// restores the exact attributes when the program exits.
#[cfg(target_os = "linux")]
#[test]
fn pty_terminal_enters_raw_keeps_isig_and_restores() {
    if skip_if_root() {
        return;
    }
    if Command::new("script")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| !s.success())
        .unwrap_or(true)
    {
        eprintln!("skipping: util-linux `script` is unavailable");
        return;
    }
    let ws = Ws::new("pty-termios");
    let ready = ws.path("ready");
    let mid = ws.path("terminal-mid");
    let decl = ws.decl(&format!(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"touch '{}'; sleep 0.4; exit 0\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
        ready.display()
    ));
    let cmd = format!(
        "before=$(stty -g); \
         ( while [ ! -e '{}' ]; do sleep 0.02; done; stty -a < /dev/tty > '{}' ) & \
         '{}' dev -f '{}' --no-open; rc=$?; wait; after=$(stty -g); \
         if [ \"$before\" = \"$after\" ]; then echo termios-restored=$rc; \
         else echo termios-changed=$rc; fi",
        ready.display(),
        mid.display(),
        bin().display(),
        decl.display()
    );
    let out = Command::new("script")
        .args(["-q", "-e", "-c", &cmd, "/dev/null"])
        .stdin(Stdio::null())
        .output()
        .expect("run script");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("termios-restored=0"),
        "the terminal attributes are restored on exit: {stdout:?} / {out:?}"
    );
    let mid_text = std::fs::read_to_string(&mid).expect("mid-run stty -a output");
    let tokens: Vec<&str> = mid_text.split_whitespace().collect();
    assert!(
        tokens.contains(&"-icanon") && tokens.contains(&"-echo"),
        "ak dev enters non-canonical no-echo mode while running: {mid_text:?}"
    );
    assert!(
        tokens.contains(&"isig"),
        "ISIG stays enabled so Ctrl+C reaches ak dev: {mid_text:?}"
    );
}

/// Non-TTY single program: stdin is inherited, stdout/stderr are pipes with
/// raw echo, the child sees `isatty=false` on every stdio fd, and the exit
/// code is still passed through.
#[test]
fn non_tty_single_program_reports_isatty_false_and_inherits_stdin() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("stdin");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"if [ -t 0 ] || [ -t 1 ] || [ -t 2 ]; then echo isatty=1; else echo isatty=0; fi; read line; echo got:$line; exit 7\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let mut child = Command::new(bin())
        .current_dir(&ws.root)
        .args(["dev", "--no-open"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ak dev");
    child
        .stdin
        .as_mut()
        .expect("stdin pipe")
        .write_all(b"hello-stdin\n")
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait ak dev");
    assert_eq!(out.status.code(), Some(7), "exit code passthrough: {out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("isatty=0") && !stdout.contains("isatty=1"),
        "non-tty child sees pipes: {stdout:?}"
    );
    assert!(
        stdout.contains("got:hello-stdin"),
        "the child read the inherited stdin: {out:?}"
    );
}

/// The `log` table is honored (not ignored) in dev; custom actions run only
/// through the dev console: the actions note appears once, nothing runs
/// unasked, and with the default `file = false` no log file is written.
#[test]
fn log_table_is_honored_and_actions_are_announced_once() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("log-actions");
    let marker = ws.path("action-ran");
    ws.decl(&format!(
        "[app]\nlog = {{ keep = 3 }}\n\n\
         [program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"true\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nlog = {{ max_size = \"10MB\" }}\n\n\
         [program.api.action.ping]\ncommand = \"touch '{}'\"\n",
        marker.display()
    ));
    let out = ws.run(&["--no-open"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("`log` tables") && !stderr.contains("are ignored"),
        "the log table is no longer announced as ignored: {stderr}"
    );
    assert_eq!(
        stderr
            .matches("custom actions run from the dev web console")
            .count(),
        1,
        "{stderr}"
    );
    assert!(!marker.exists(), "a declared action must not run");
    let mut entries: Vec<_> = std::fs::read_dir(&ws.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, [DECLARATION_FILE], "no log file was created");
}

/// Dev defaults to `log.file = false`: rotation keys are accepted but produce
/// no file, no archive and no ignore note; `file = false` behaves the same.
#[cfg(unix)]
#[test]
fn dev_log_file_default_and_false_write_no_files() {
    if skip_if_root() {
        return;
    }
    for (tag, log_table) in [
        ("default", "log = { max_size = \"1KB\", keep = 1 }"),
        (
            "off",
            "log = { file = false, max_size = \"1KB\", keep = 1 }",
        ),
    ] {
        let ws = Ws::new(&format!("log-off-{tag}"));
        for d in ["apps", "state", "logs"] {
            std::fs::create_dir_all(ws.path(d)).unwrap();
        }
        let cfg = ws.path("daemon.toml");
        std::fs::write(
            &cfg,
            format!(
                "[daemon]\napp_dir = \"{}\"\nstate_dir = \"{}\"\nlog_dir = \"{}\"\n\
                 socket = \"{}\"\n\n[app-default]\nstartsecs = 0.0\n",
                ws.path("apps").display(),
                ws.path("state").display(),
                ws.path("logs").display(),
                ws.path("ak.sock").display()
            ),
        )
        .unwrap();
        ws.decl(&format!(
            "[program.api]\ncommand = \"sh\"\n\
             args = [\"-c\", \"i=0; while [ $i -lt 40 ]; do echo line-$i-xxxxxxxxxxxxxxxx; i=$((i+1)); done\"]\n\
             startsecs = 0.0\nrestart = \"no\"\n{log_table}\n"
        ));
        let out = ws.run(&["-c", cfg.to_str().unwrap(), "--no-open"]);
        assert_eq!(out.status.code(), Some(0), "{tag}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("line-39-"), "{tag}: {stdout}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("ignored"), "{tag}: {stderr}");
        assert!(
            !ws.path(".appkeeper").exists(),
            "{tag}: default/file=false writes no log directory"
        );
        for d in ["apps", "state", "logs"] {
            let count = std::fs::read_dir(ws.path(d)).unwrap().count();
            assert_eq!(count, 0, "{tag}: {d} stays empty");
        }
    }
}

/// `log.file = true` writes `{declaration dir}/.appkeeper/logs/{name}.out.log`
/// and rotates archives (`.1.gz`, keep = 1) while leaving the daemon `log_dir`
/// untouched.
#[cfg(unix)]
#[test]
fn dev_log_file_true_writes_beside_declaration_and_rotates() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("log-file-on");
    for d in ["apps", "state", "logs"] {
        std::fs::create_dir_all(ws.path(d)).unwrap();
    }
    let cfg = ws.path("daemon.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\napp_dir = \"{}\"\nstate_dir = \"{}\"\nlog_dir = \"{}\"\n\
             socket = \"{}\"\n\n[app-default]\nstartsecs = 0.0\n",
            ws.path("apps").display(),
            ws.path("state").display(),
            ws.path("logs").display(),
            ws.path("ak.sock").display()
        ),
    )
    .unwrap();
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"i=0; while [ $i -lt 80 ]; do echo line-$i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); sleep 0.01; done\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\
         log = { file = true, max_size = \"1KB\", keep = 1 }\n",
    );
    let out = ws.run(&["-c", cfg.to_str().unwrap(), "--no-open"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("ignored"), "{stderr}");

    let dir = ws.path(".appkeeper").join("logs");
    let current = dir.join("api.out.log");
    assert!(
        current.exists(),
        "current log file at {}",
        current.display()
    );
    let text = std::fs::read_to_string(&current).unwrap();
    assert!(
        text.contains("line-79-"),
        "newest lines in current: {text:?}"
    );
    let archive = dir.join("api.out.log.1.gz");
    assert!(
        archive.exists(),
        "rotation produced the .1.gz archive under {}",
        dir.display()
    );
    assert!(
        !dir.join("api.out.log.2.gz").exists(),
        "keep = 1 bounds the archives"
    );
    // The archive is a real gzip file with earlier log content.
    {
        use std::io::Read;
        let file = std::fs::File::open(&archive).unwrap();
        let mut text = String::new();
        flate2::read::GzDecoder::new(file)
            .read_to_string(&mut text)
            .expect("archive decompresses");
        assert!(
            text.contains("line-"),
            "archive holds rotated lines: {text:?}"
        );
    }
    // The daemon's configured dirs were never touched.
    for d in ["apps", "state", "logs"] {
        let count = std::fs::read_dir(ws.path(d)).unwrap().count();
        assert_eq!(count, 0, "daemon {d} dir stays empty");
    }
}

/// The dev web console log view reads the in-memory ring (query + follow),
/// independent of whether `log.file = true` also writes files.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dev_console_ring_query_and_follow_work_with_log_file() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as ClientMessage;

    if skip_if_root() {
        return;
    }
    let ws = Ws::new("log-file-console");
    let trigger = ws.path("follow-trigger");
    ws.decl(&format!(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo first-line; while [ ! -e '{}' ]; do sleep 0.05; done; echo follow-line; sleep 30\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\
         log = {{ file = true, max_size = \"1KB\", keep = 1 }}\n",
        trigger.display()
    ));
    let running = ws.start(&["--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lines = log_lines(&dev_logs(&base, &cookie, "api", "out"));
        if lines.iter().any(|l| l == "first-line") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ring query did not see first-line: {lines:?}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    // The file sink is active at the same time.
    assert!(ws.path(".appkeeper/logs/api.out.log").exists());

    let ws_url = base.replacen("http://", "ws://", 1) + "/ws";
    let mut request =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
            ws_url.as_str(),
        )
        .expect("ws request");
    request
        .headers_mut()
        .insert("Cookie", cookie.parse().expect("cookie header"));
    let (mut socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("ws connect");
    let action = serde_json::json!({
        "action": "subscribe", "program": "api", "stream": "out"
    });
    socket
        .send(ClientMessage::Binary(
            serde_json::to_vec(&action).unwrap().into(),
        ))
        .await
        .expect("subscribe send");
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut triggered = false;
    while tokio::time::Instant::now() < deadline && !collected.contains("follow-line") {
        let msg = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("a ws frame arrives")
            .expect("stream stays open")
            .unwrap();
        let data = msg.into_data();
        if data.first() != Some(&3) || data.len() < 4 {
            continue;
        }
        let name_len = u16::from_be_bytes([data[1], data[2]]) as usize;
        if data.len() < 3 + name_len + 1 {
            continue;
        }
        let text = String::from_utf8_lossy(&data[3 + name_len + 1..]);
        collected.push_str(&text);
        if !triggered && collected.contains("first-line") {
            triggered = true;
            std::fs::write(&trigger, "").unwrap();
        }
    }
    assert!(
        collected.contains("first-line"),
        "ring tail was replayed: {collected:?}"
    );
    assert!(
        collected.contains("follow-line"),
        "new line was followed: {collected:?}"
    );
    let _ = socket.close(None).await;
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// The bootstrap URL `ak dev` prints on stderr: `(base, token)`.
fn dev_console_parts(stderr: &str) -> (String, String) {
    let url = stderr
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("ak: dev webui: "))
        .expect("the console bootstrap URL on stderr");
    let (base, token) = url.split_once("/?token=").expect("URL carries ?token=");
    (base.to_string(), token.to_string())
}

/// Exchange the bootstrap token for a session cookie (the dev host's only
/// session entry point; the log endpoint requires it).
fn dev_session(base: &str, token: &str) -> String {
    let agent = ureq::Agent::new_with_defaults();
    let resp = agent
        .post(&format!("{base}/api/auth"))
        .header("Content-Type", "application/json")
        .send(format!(r#"{{"token":"{token}"}}"#))
        .expect("exchange the dev bootstrap token");
    assert_eq!(resp.status().as_u16(), 200, "auth exchange status");
    resp.headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .expect("the session cookie")
        .to_string()
}

/// GET one program's log tail from the dev console and parse the daemon-shape
/// document (`{program, lines}`).
fn dev_logs(base: &str, cookie: &str, program: &str, stream: &str) -> serde_json::Value {
    let agent = ureq::Agent::new_with_defaults();
    let mut resp = agent
        .get(&format!(
            "{base}/api/programs/{program}/logs?stream={stream}"
        ))
        .header("Cookie", cookie)
        .call()
        .expect("read the dev log endpoint");
    assert_eq!(resp.status().as_u16(), 200, "dev logs status");
    let body = resp.body_mut().read_to_string().expect("log body");
    serde_json::from_str(&body).expect("the daemon-shape log document")
}

fn log_lines(doc: &serde_json::Value) -> Vec<String> {
    doc["lines"]
        .as_array()
        .expect("lines array")
        .iter()
        .map(|line| line.as_str().expect("string line").to_string())
        .collect()
}

/// GET the dev console's shared status projection.
fn dev_overview(base: &str, cookie: &str) -> serde_json::Value {
    let agent = ureq::Agent::new_with_defaults();
    let mut resp = agent
        .get(&format!("{base}/api/overview"))
        .header("Cookie", cookie)
        .call()
        .expect("read the dev overview endpoint");
    assert_eq!(resp.status().as_u16(), 200, "dev overview status");
    let body = resp.body_mut().read_to_string().expect("overview body");
    serde_json::from_str(&body).expect("the overview JSON document")
}

fn overview_program<'a>(overview: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    overview["programs"]
        .as_array()
        .and_then(|programs| programs.iter().find(|p| p["name"].as_str() == Some(name)))
        .unwrap_or_else(|| panic!("program {name:?} in the projection: {overview}"))
}

/// `log.buffer_size` is a memory-budget field, not a rotation field: the
/// declaration override and the `-c` `[app-default]` default both project
/// (`web` 1KB, `api` 2KB), the dev daemon projection reports the built-in 2MB
/// (never the daemon config's `log_buffer_size`), there is no legacy
/// `log_buffer_lines`, and no ignore note is printed for `buffer_size` alone.
/// Nothing is written under the `-c` app/state/log dirs or the socket path.
#[test]
fn dev_log_buffer_bytes_follow_the_declaration_and_app_default() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-buffer-proj");
    let cfg = ws.path("daemon.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\nlog_buffer_size = \"1MB\"\napp_dir = \"{}\"\nstate_dir = \"{}\"\n\
             log_dir = \"{}\"\nsocket = \"{}\"\n\n\
             [app-default]\nlog = {{ buffer_size = \"2KB\" }}\n",
            ws.path("apps").display(),
            ws.path("state").display(),
            ws.path("logs").display(),
            ws.path("ak.sock").display()
        ),
    )
    .unwrap();
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo web-ready; sleep 30\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\
         log = { buffer_size = \"1KB\" }\n\n\
         [program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo api-ready; sleep 30\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    let running = ws.start(&["-c", cfg.to_str().unwrap(), "--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    assert!(
        !err.contains("`log` tables") && !err.contains("ignored"),
        "the log table is no longer ignored: {err}"
    );
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let overview = loop {
        let overview = dev_overview(&base, &cookie);
        let ready = overview["programs"]
            .as_array()
            .map(|ps| {
                ["web", "api"]
                    .iter()
                    .all(|name| ps.iter().any(|p| p["name"].as_str() == Some(name)))
            })
            .unwrap_or(false);
        if ready {
            break overview;
        }
        assert!(
            Instant::now() < deadline,
            "both programs never appeared in the projection: {overview}"
        );
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(
        overview["daemon"]["log_buffer_bytes"].as_u64(),
        Some(2 * 1024 * 1024),
        "dev never reads daemon.log_buffer_size; its daemon projection is the built-in 2MB: {}",
        overview["daemon"]
    );
    assert!(
        overview["daemon"].get("log_buffer_lines").is_none(),
        "the legacy daemon line-count field is gone: {}",
        overview["daemon"]
    );
    let web = overview_program(&overview, "web");
    let api = overview_program(&overview, "api");
    assert_eq!(
        web["log_buffer_bytes"].as_u64(),
        Some(1024),
        "the declaration log.buffer_size override is projected: {web}"
    );
    assert_eq!(
        api["log_buffer_bytes"].as_u64(),
        Some(2048),
        "the -c [app-default] log.buffer_size default is projected: {api}"
    );
    assert!(
        web.get("log_buffer_lines").is_none() && api.get("log_buffer_lines").is_none(),
        "program projections carry no legacy line-count field: {web} / {api}"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
    assert!(
        !ws.read("ak.err").contains("ignored"),
        "no ignore note is printed: {}",
        ws.read("ak.err")
    );
    for path in ["apps", "state", "logs", "ak.sock"] {
        assert!(!ws.path(path).exists(), "ak dev must not create {path}");
    }
}

/// The out and err streams share one byte budget; eviction keeps the newest
/// lines and the retained text across both streams never exceeds the budget.
#[test]
fn dev_log_ring_shares_one_byte_budget_across_out_and_err() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-shared-budget");
    ws.decl(
        "[program.shared]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"i=0; while [ $i -lt 60 ]; do echo out-$i-padding-padding-padding; i=$((i+1)); done; sleep 0.4; i=0; while [ $i -lt 40 ]; do echo err-$i-padding-padding-padding >&2; i=$((i+1)); done; sleep 30\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\
         log = { buffer_size = \"2KB\" }\n",
    );
    let running = ws.start(&["--no-open"]);
    ws.wait_stream(
        "ak.out",
        "out-59-padding-padding-padding",
        Duration::from_secs(10),
    );
    ws.wait_stream(
        "ak.err",
        "err-39-padding-padding-padding",
        Duration::from_secs(10),
    );
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let (out_lines, err_lines) = loop {
        let out_lines = log_lines(&dev_logs(&base, &cookie, "shared", "out"));
        let err_lines = log_lines(&dev_logs(&base, &cookie, "shared", "err"));
        if out_lines
            .iter()
            .any(|l| l == "out-59-padding-padding-padding")
            && err_lines
                .iter()
                .any(|l| l == "err-39-padding-padding-padding")
        {
            break (out_lines, err_lines);
        }
        assert!(
            Instant::now() < deadline,
            "the newest lines never reached the rings: out={:?} err={:?}",
            out_lines.iter().rev().take(3).collect::<Vec<_>>(),
            err_lines.iter().rev().take(3).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    let total_bytes: usize = out_lines
        .iter()
        .chain(err_lines.iter())
        .map(String::len)
        .sum();
    assert!(
        total_bytes <= 2048,
        "out+err share one 2KB budget, retained {total_bytes} bytes: out={out_lines:?} err={err_lines:?}"
    );
    assert!(
        !out_lines.is_empty() && !err_lines.is_empty(),
        "both streams stay represented in the shared buffer"
    );
    assert!(
        !out_lines.iter().any(|l| l.starts_with("out-0-")),
        "the oldest lines were evicted: {out_lines:?}"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// A single line longer than the budget is cut to its leading valid UTF-8
/// prefix in memory (old lines evicted), while the terminal echo keeps the
/// complete original line.
#[test]
fn dev_log_ring_truncates_an_overlong_line_to_the_leading_prefix() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-overlong-line");
    ws.decl(
        r#"[program.big]
command = "sh"
args = ["-c", "echo old-line; i=0; while [ $i -lt 5000 ]; do printf A; i=$((i+1)); done; printf '\\n'; sleep 30"]
startsecs = 0.0
restart = "no"
log = { buffer_size = "1KB" }
"#,
    );
    let running = ws.start(&["--no-open"]);
    let full_line = "A".repeat(5000);
    ws.wait_stream("ak.out", &full_line, Duration::from_secs(10));
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let lines = loop {
        let lines = log_lines(&dev_logs(&base, &cookie, "big", "out"));
        if lines.iter().any(|l| l.len() == 1024) {
            break lines;
        }
        assert!(
            Instant::now() < deadline,
            "the overlong line never entered the ring as a 1KB prefix: {:?}",
            lines.iter().map(String::len).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(
        lines,
        vec!["A".repeat(1024)],
        "only the 1KB leading prefix remains; the older line was evicted"
    );
    assert!(
        !lines.iter().any(|l| l == "old-line"),
        "the older line was evicted by the overlong line: {lines:?}"
    );
    // The terminal echo kept the complete original line (no truncation).
    assert!(
        ws.read("ak.out").contains(&full_line),
        "terminal echo keeps the full overlong line"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// Real binary, real console: the ring accumulated across program restarts
/// (the pre-restart line stays in the tail) and a new `ak dev` instance sees
/// none of the previous run's program logs.
#[test]
fn dev_console_ring_accumulates_across_restarts_and_clears_between_runs() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-ring-logs");
    ws.decl(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo spawn-$$$$; sleep 0.05; exit 0\"]\n\
         startsecs = 0.0\n\
         restart = \"always\"\n\
         restart_backoff = 0.2\n",
    );
    let running = ws.start(&["--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let lines = loop {
        let doc = dev_logs(&base, &cookie, "api", "out");
        let lines = log_lines(&doc);
        let spawns: Vec<&String> = lines.iter().filter(|l| l.starts_with("spawn-")).collect();
        // A snapshot holding two different spawns proves the old run's line
        // was kept, not replaced when the program restarted.
        if spawns.len() >= 2 && spawns[0] != spawns[spawns.len() - 1] {
            break lines;
        }
        assert!(
            Instant::now() < deadline,
            "the ring did not accumulate across restarts: {lines:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        lines.iter().all(|l| l.starts_with("spawn-")),
        "the lifecycle events never enter the program log: {lines:?}"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));

    // A fresh run gets fresh in-memory rings: none of the old spawn lines can
    // be read from the new console.
    ws.decl(
        "[program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo fresh-line; sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let fresh_run = ws.start(&["--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let fresh_lines = loop {
        let lines = log_lines(&dev_logs(&base, &cookie, "api", "out"));
        if lines.iter().any(|l| l == "fresh-line") {
            break lines;
        }
        assert!(
            Instant::now() < deadline,
            "the fresh run's output did not reach its own ring: {lines:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        !fresh_lines.iter().any(|l| l.starts_with("spawn-")),
        "a new dev instance must not see the previous run's logs: {fresh_lines:?}"
    );
    signal(fresh_run.pid(), "TERM");
    assert_eq!(fresh_run.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// Multi-program real binary: each program's stdout/stderr lands in its own
/// stream ring (no cross-program mixing, no lifecycle lines), while the
/// terminal renders both streams with the `[<name>] ` prefix.
#[test]
fn multi_program_console_rings_are_per_program_and_stream() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-multi-logs");
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo web-out; echo web-err >&2; sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n\
         \n\
         [program.api]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"echo api-out; echo api-err >&2; sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let running = ws.start(&["--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    let expected = [
        ("web", "out", "web-out"),
        ("web", "err", "web-err"),
        ("api", "out", "api-out"),
        ("api", "err", "api-err"),
    ];
    loop {
        let mut all_seen = true;
        for (program, stream, line) in expected {
            let lines = log_lines(&dev_logs(&base, &cookie, program, stream));
            if lines != [line.to_string()] {
                all_seen = false;
                assert!(
                    Instant::now() < deadline,
                    "program {program} {stream} ring became {lines:?}, expected [{line:?}]"
                );
                break;
            }
        }
        if all_seen {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let stdout = ws.read("ak.out");
    assert!(stdout.contains("[web] web-out"), "{stdout}");
    assert!(stdout.contains("[api] api-out"), "{stdout}");
    let stderr = ws.wait_stream("ak.err", "[api] api-err", Duration::from_secs(5));
    assert!(stderr.contains("[web] web-err"), "{stderr}");
    assert!(stderr.contains("[api] api-err"), "{stderr}");
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// The console tail comes from the live ring, not only from the terminal
/// echo or an EOF/rotation flush: an idle program's complete lines (here a
/// burst ending in `tail-marker` followed by a long sleep) must already be
/// queryable. New output arrives while the program sits idle after the burst,
/// so no later read can be relied on to flush the pending batch.
#[test]
fn dev_console_tail_shows_the_last_line_while_the_program_idles() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-idle-tail");
    // ~4k complete lines (> FLUSH_BYTES), then a marker and an idle sleep:
    // the marker is the last line the pump will read until shutdown.
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"i=0; while [ $i -lt 4000 ]; do echo pad-$i-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding-padding; i=$((i+1)); done; echo tail-marker; sleep 30\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let running = ws.start(&["--no-open"]);
    // The terminal echo is immediate; wait for it to prove the child wrote
    // the marker, then give the ring its chance to publish it.
    ws.wait_stream("ak.out", "tail-marker", Duration::from_secs(10));
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(3);
    let lines = loop {
        let lines = log_lines(&dev_logs(&base, &cookie, "web", "out"));
        if lines.iter().any(|l| l == "tail-marker") {
            break lines;
        }
        assert!(
            Instant::now() < deadline,
            "the idle program's last line never entered the console ring: \
             tail={:?}",
            lines.iter().rev().take(5).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(
        lines.last().map(String::as_str),
        Some("tail-marker"),
        "the marker is the newest ring line"
    );
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("pad-") || l == "tail-marker"),
        "no lifecycle event is mixed into the program log: {lines:?}"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}

/// The stop path drains the pumps after the child is reaped: a final line
/// emitted while handling SIGTERM is already in the ring when the console
/// stop request returns, so a stop/restart cannot lose the program's tail.
#[test]
fn dev_console_stop_flushes_the_final_program_tail() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("dev-stop-tail");
    ws.decl(
        "[program.web]\n\
         command = \"sh\"\n\
         args = [\"-c\", \"trap 'echo tail-on-stop; exit 0' TERM; echo ready-line; while true; do sleep 0.05; done\"]\n\
         startsecs = 0.0\n\
         restart = \"no\"\n",
    );
    let running = ws.start(&["--no-open"]);
    let err = ws.wait_stream("ak.err", "ak: dev webui: ", Duration::from_secs(10));
    let (base, token) = dev_console_parts(&err);
    let cookie = dev_session(&base, &token);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lines = log_lines(&dev_logs(&base, &cookie, "web", "out"));
        if lines.iter().any(|l| l == "ready-line") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the ready line never entered the ring: {lines:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let agent = ureq::Agent::new_with_defaults();
    let resp = agent
        .post(&format!("{base}/api/programs/web/stop"))
        .header("Cookie", &cookie)
        .send("")
        .expect("stop through the dev console");
    assert_eq!(resp.status().as_u16(), 200, "the console stop status");
    let lines = log_lines(&dev_logs(&base, &cookie, "web", "out"));
    assert_eq!(
        lines,
        vec!["ready-line".to_string(), "tail-on-stop".to_string()],
        "the final line is already flushed when stop returns: {lines:?}"
    );
    signal(running.pid(), "TERM");
    assert_eq!(running.wait(), 130, "{:?}", ws.read("ak.err"));
}
