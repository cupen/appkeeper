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

fn bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ak"))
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
            .args(args)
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
            .args(args)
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

fn skip_if_root() -> bool {
    if running_as_root() {
        eprintln!("skipping: `ak dev` refuses to run elevated");
        true
    } else {
        false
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
            .args(args)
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
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
}

/// Single program under a real pseudo-terminal: with the console on (the
/// default) stdout is a pipe (not a TTY) and the output still appears on the
/// terminal; `--no-webui` keeps the inherited stdio/TTY. Linux-only: the
/// check rides util-linux `script`.
#[cfg(target_os = "linux")]
#[test]
fn single_program_stdout_tty_depends_on_the_console() {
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
         args = [\"-c\", \"if [ -t 1 ]; then echo stdout_is_tty=1; else echo stdout_is_tty=0; fi; echo visible-line; sleep 0.1\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let run = |extra: &str| -> Output {
        let cmd = if extra.is_empty() {
            format!("{} dev -f {} --no-open", bin().display(), decl.display())
        } else {
            format!("{} dev -f {} {}", bin().display(), decl.display(), extra)
        };
        Command::new("script")
            .args(["-q", "-e", "-c", &cmd, "/dev/null"])
            .stdin(Stdio::null())
            .output()
            .expect("run script")
    };
    // Default (console on): captured through a pipe, output still echoed raw.
    let out = run("");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("stdout_is_tty=0") && !stdout.contains("stdout_is_tty=1"),
        "default capture makes stdout a pipe: {stdout:?} / {out:?}"
    );
    assert!(
        stdout.contains("visible-line"),
        "captured output is still echoed to the terminal: {stdout:?}"
    );

    // --no-webui: inherited stdio, the child detects a TTY.
    let out = run("--no-webui");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("stdout_is_tty=1"),
        "--no-webui keeps the child's TTY: {stdout:?} / {out:?}"
    );
    assert!(
        stdout.contains("visible-line"),
        "the passthrough output still appears: {stdout:?}"
    );
}

/// Single program with the console on: stdin still inherits `ak dev`'s stdin
/// (only stdout/stderr are captured).
#[test]
fn default_capture_still_inherits_stdin() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("stdin");
    ws.decl(
        "[program.api]\ncommand = \"sh\"\n\
         args = [\"-c\", \"read line; echo got:$line\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    );
    use std::io::Write;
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
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("got:hello-stdin"),
        "the child read the inherited stdin: {out:?}"
    );
}

/// `log` tables are unsupported in this mode and custom actions run only
/// through the dev console: the log table gets exactly one stderr note, the
/// actions note says where they run (add-dev-webui), nothing runs unasked and
/// no log file is written (task 3.4).
#[test]
fn ignored_log_and_action_features_are_announced_once() {
    if skip_if_root() {
        return;
    }
    let ws = Ws::new("ignore");
    let marker = ws.path("action-ran");
    ws.decl(&format!(
        "[app]\nlog = {{ keep = 3 }}\n\n\
         [program.api]\ncommand = \"sh\"\nargs = [\"-c\", \"true\"]\n\
         startsecs = 0.0\nrestart = \"no\"\nlog = {{ max_size = \"10MB\" }}\n\n\
         [program.api.action.ping]\ncommand = \"touch '{}'\"\n",
        marker.display()
    ));
    let out = ws.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .matches("`log` tables (rotation) are ignored")
            .count(),
        1,
        "{stderr}"
    );
    assert_eq!(
        stderr
            .matches("custom actions run from the dev web console")
            .count(),
        1,
        "{stderr}"
    );
    assert!(!marker.exists(), "a declared action must not run");
    let entries: Vec<_> = std::fs::read_dir(&ws.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, [DECLARATION_FILE], "no log file was created");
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
        !err.contains("`log` tables (rotation) are ignored"),
        "log.buffer_size alone is not an ignored rotation field: {err}"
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
        !ws.read("ak.err")
            .contains("`log` tables (rotation) are ignored"),
        "no rotation ignore note is printed for log.buffer_size: {}",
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
