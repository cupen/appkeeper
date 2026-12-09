//! `ak dev` integration tests (add-foreground-run task 5.2).
//!
//! Everything here runs the REAL binary as a child process — the foreground
//! runner owns signal handling, stdio and exit codes, which only exist across
//! a process boundary. No network and no fixed ports are used; the only
//! listeners are ephemeral `127.0.0.1:0` sockets owned by the test itself.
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

/// Single program: stdout/stderr are inherited (no prefix), lifecycle events
/// go to stderr, and the child's exit code is passed through.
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
/// writes nothing into `app_dir` / `state_dir` / `log_dir`.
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
        for d in ["apps", "state", "logs"] {
            let mut stack = vec![ws.path(d)];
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
    assert_eq!(before, snapshot(), "zero writes under app/state/log dirs");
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

/// Under a real pseudo-terminal the single child still sees a TTY (the direct
/// shape inherits stdio and does not create a process group). Linux-only: the
/// check rides util-linux `script`.
#[cfg(target_os = "linux")]
#[test]
fn single_program_keeps_tty_semantics() {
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
         args = [\"-c\", \"if [ -t 1 ]; then echo TTY; else echo NOTTY; fi; sleep 0.1\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    )
    .unwrap();
    let cmd = format!("{} dev -f {}", bin().display(), decl.display());
    let out = Command::new("script")
        .args(["-q", "-e", "-c", &cmd, "/dev/null"])
        .stdin(Stdio::null())
        .output()
        .expect("run script");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("TTY") && !stdout.contains("NOTTY"),
        "the child must see the terminal: {stdout:?} / {out:?}"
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
