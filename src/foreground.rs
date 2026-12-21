//! `ak dev` host wiring (add-dev-webui D4/D5): the terminal-facing shell
//! around the shared [`Supervisor`] engine, plus the exit-code mapping and
//! the embedded console lifecycle.
//!
//! Ordering, dependency waiting, health scheduling, stopping and the seven
//! state machine all live in `supervisor.rs` / `program.rs` — this module only
//! installs stop signals, presents lifecycle lines (a read-only state diff),
//! serves the console, and maps the engine's returned fact to an exit code.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The shim's error context is only attached on the non-unix signal path.
#[cfg(not(unix))]
use anyhow::Context;
use anyhow::Result;

use crate::program::{ExitOutcome, ManagedProgram, ProgramState};
use crate::supervisor::{RunOutcome, Supervisor, SupervisorState};
use crate::web::{self, WebuiLifecycle};

/// `ak dev` exits with this code after a signal-driven shutdown (design D7).
const EXIT_SIGNALLED: i32 = 130;
/// `ak dev` exits with this code when a program enters `fatal`.
const EXIT_FATAL: i32 = 1;
/// Terminal renderer cadence: the historical foreground feel, and fine enough
/// that a `startsecs = 0` promotion is not skipped.
const RENDER_POLL: Duration = Duration::from_millis(50);
/// The dev console binds a system-assigned loopback port (never a wildcard:
/// `webui-api` / `foreground-run` require `127.0.0.1` only).
const CONSOLE_LISTEN: &str = "127.0.0.1:0";
/// How long the console start waits for the bind report before assuming a
/// slow bind and continuing without a URL.
const CONSOLE_BIND_WAIT: Duration = Duration::from_secs(5);
/// How long the console thread gets to finish after `run` returns (the same
/// budget as the daemon's `WS_LIVE_DRAIN`).
const CONSOLE_JOIN_BUDGET: Duration = Duration::from_secs(3);

// -- elevation ---------------------------------------------------------------

/// Pure elevation rule (task 1.3): an effective uid of 0 is refused on every
/// platform path that expresses elevation as a uid. Kept pure so the decision
/// is unit-testable without privileges.
pub fn elevation_rejected(euid: u32) -> bool {
    euid == 0
}

/// Is this process running elevated (root on unix, an administrator token on
/// Windows)? The check runs before any declaration is read (design D4).
pub fn session_elevated() -> bool {
    #[cfg(unix)]
    {
        elevation_rejected(crate::config::effective_uid())
    }
    #[cfg(windows)]
    {
        crate::service::is_admin()
    }
}

// -- signals -----------------------------------------------------------------

/// Install the platform's termination-signal handler. It records the
/// signal-driven shutdown (so the exit code can be 130) and asks the engine to
/// stop through the same `request_shutdown` the daemon uses. One delivery is
/// enough to start the shutdown; repeated deliveries are idempotent (design
/// D7).
pub fn install_stop_signals(signalled: Arc<AtomicBool>, sup: &Arc<Supervisor>) -> Result<()> {
    let sup = Arc::clone(sup);
    #[cfg(unix)]
    {
        crate::shutdown_signal::install_signals_with_signal(
            &crate::shutdown_signal::FOREGROUND_SIGNALS,
            move |sig| {
                // Restore the terminal's direct Ctrl+C semantics for the pty
                // single-program shape: forward SIGINT/SIGQUIT to the live
                // program groups BEFORE requesting shutdown. Repeated
                // deliveries during the stop sequence are no-ops.
                if matches!(sig, libc::SIGINT | libc::SIGQUIT) && !sup.shutdown_requested() {
                    let mapped = if sig == libc::SIGINT {
                        crate::platform::Signal::Int
                    } else {
                        crate::platform::Signal::Quit
                    };
                    sup.forward_signal_to_program_groups(mapped);
                }
                signalled.store(true, Ordering::SeqCst);
                sup.request_shutdown();
            },
        )
    }
    #[cfg(not(unix))]
    {
        // `ctrlc` covers both Ctrl+C and Ctrl+Break on Windows.
        ctrlc::set_handler(move || {
            signalled.store(true, Ordering::SeqCst);
            sup.request_shutdown();
        })
        .context("failed to install the Ctrl+C / Ctrl+Break handler")
    }
}

/// Forward terminal resizes (`SIGWINCH`) to every pty-backed program. The
/// watcher is detached and only lives as long as the process.
pub fn install_winch_forwarding(sup: &Arc<Supervisor>) -> Result<()> {
    let sup = Arc::clone(sup);
    crate::platform::install_winch_watcher(move || {
        if let Some((rows, cols)) = crate::platform::terminal_size() {
            sup.resize_ptys(rows, cols);
        }
    })
    .map_err(anyhow::Error::msg)
}

// -- exit code ---------------------------------------------------------------

/// The exit-code inputs of one program (pure, task 5.1).
#[derive(Debug, Clone, Copy)]
struct ExitInput<'a> {
    outcome: ExitOutcome,
    expected: &'a [i32],
    fatal: bool,
}

/// Compute the foreground exit code from the final program outcomes (design
/// D7): single-program passthrough (128+signal when signalled), multi-program
/// 0 when every code is expected, 1 when any is not, 1 on fatal, never 3.
fn summarize_exit(single: bool, inputs: &[ExitInput<'_>]) -> i32 {
    if single {
        let Some(input) = inputs.first() else {
            return 0;
        };
        if input.fatal {
            return EXIT_FATAL;
        }
        return match input.outcome {
            ExitOutcome::Code(code) => code,
            ExitOutcome::Signalled(sig) => 128 + sig,
            ExitOutcome::None => 0,
        };
    }
    let mut unexpected = false;
    for input in inputs {
        if input.fatal {
            return EXIT_FATAL;
        }
        match input.outcome {
            ExitOutcome::Code(code) => {
                if !input.expected.contains(&code) {
                    unexpected = true;
                }
            }
            ExitOutcome::Signalled(_) => unexpected = true,
            ExitOutcome::None => {}
        }
    }
    if unexpected { EXIT_FATAL } else { 0 }
}

/// The exit inputs read from the live supervisor state instead of the old
/// foreground slots (add-dev-webui D4): every program's last outcome, its
/// declared expected codes and whether it is fatal.
fn exit_summary(st: &SupervisorState, single: bool) -> i32 {
    let inputs: Vec<ExitInput<'_>> = st
        .programs
        .values()
        .map(|p| ExitInput {
            outcome: p.last_outcome(),
            expected: &p.def.exit_codes,
            fatal: p.state() == ProgramState::Fatal,
        })
        .collect();
    summarize_exit(single, &inputs)
}

/// Map the engine's returned fact to the `ak dev` exit code (design D4). The
/// engine decides *that* the run ended; the host decides what it means.
pub fn exit_code(outcome: RunOutcome, signalled: bool, st: &SupervisorState, single: bool) -> i32 {
    match outcome {
        RunOutcome::Shutdown => {
            if signalled {
                EXIT_SIGNALLED
            } else {
                EXIT_FATAL
            }
        }
        RunOutcome::Fatal => EXIT_FATAL,
        RunOutcome::AllTerminal => exit_summary(st, single),
    }
}

// -- terminal renderer (design D5) -------------------------------------------

/// One program's observable facts. The diff is driven by cumulative counters
/// where a field is transient (`total_exits`, the health trip counters), so
/// events the engine performed under the state lock are still reported.
#[derive(Debug, Clone, PartialEq)]
struct Observed {
    state: ProgramState,
    pid: Option<u32>,
    total_exits: u64,
    health_trips: u32,
    health_restarts: u32,
    outcome: ExitOutcome,
    /// The last attempt's spawn/sandbox error (wins over the outcome).
    error: Option<String>,
    fatal: Option<String>,
}

impl Observed {
    fn of(p: &ManagedProgram) -> Self {
        Observed {
            state: p.state(),
            pid: p.pid(),
            total_exits: p.total_exits(),
            health_trips: p.health_trips(),
            health_restarts: p.health_restarts(),
            outcome: p.last_outcome(),
            error: p.last_exit_error().map(String::from),
            fatal: p.fatal_reason().map(String::from),
        }
    }

    /// The most recent unambiguous failure cause, exactly like the historical
    /// foreground loop: a recorded start error wins over the exit outcome
    /// because a failed spawn produces no child outcome at all.
    fn cause(&self) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        match self.outcome {
            ExitOutcome::Code(code) => Some(format!("exit code {code}")),
            ExitOutcome::Signalled(sig) => Some(format!("signal {sig}")),
            ExitOutcome::None => None,
        }
    }

    fn outcome_detail(&self) -> String {
        match self.outcome {
            ExitOutcome::Code(code) => format!("exit code {code}"),
            ExitOutcome::Signalled(sig) => format!("signal {sig}"),
            ExitOutcome::None => "no child".to_string(),
        }
    }
}

/// One lifecycle line. Rendering is byte-for-byte the historical foreground
/// format (`[<名>] …`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Unhealthy,
    RestartingUnhealthy,
    Starting(Option<u32>),
    Running,
    Restarting(Option<String>),
    Exited(String),
    Fatal {
        reason: String,
        cause: Option<String>,
    },
    Stopping,
}

impl Line {
    fn render(&self, name: &str) -> String {
        match self {
            Line::Unhealthy => format!("[{name}] unhealthy"),
            Line::RestartingUnhealthy => format!("[{name}] restarting (unhealthy)"),
            Line::Starting(Some(pid)) => format!("[{name}] starting (pid {pid})"),
            Line::Starting(None) => format!("[{name}] starting"),
            Line::Running => format!("[{name}] running"),
            Line::Restarting(None) => format!("[{name}] restarting"),
            Line::Restarting(Some(cause)) => format!("[{name}] restarting ({cause})"),
            Line::Exited(detail) => format!("[{name}] exited ({detail})"),
            Line::Fatal { reason, cause } => {
                let mut line = format!("[{name}] fatal: {reason}");
                // A dependency-only fatal already carries its own reason.
                if !reason.starts_with("dependencies unavailable:")
                    && let Some(cause) = cause
                {
                    line.push_str(&format!(" ({cause})"));
                }
                line
            }
            Line::Stopping => format!("[{name}] stopping"),
        }
    }
}

fn fatal_line(now: &Observed, cause: Option<String>) -> Line {
    Line::Fatal {
        reason: now.fatal.clone().unwrap_or_else(|| "unknown".to_string()),
        cause,
    }
}

/// Derive the lifecycle lines for one program between two observations (pure).
///
/// The old loop emitted these while it owned the state lock; a read-only diff
/// can miss a state that only lasts one tick (a retry `Backoff`, a `Stopping`
/// window held by a blocking stop). Two rules keep the output faithful
/// without inventing events:
/// * an exit is detected through the monotonic `total_exits` counter, and a
///   retry that ran inside one poll window is reconstructed from the attempt
///   count;
/// * the health trip counters reconstruct `unhealthy` / `restarting
///   (unhealthy)` because the flags themselves are cleared by `stop`/exit
///   before a poll can read them.
fn derive(prev: Option<&Observed>, now: &Observed) -> Vec<Line> {
    let mut out = Vec::new();
    let prev_trips = prev.map_or(0, |p| p.health_trips);
    let prev_restarts = prev.map_or(0, |p| p.health_restarts);
    if now.health_trips > prev_trips {
        out.push(Line::Unhealthy);
    }
    if now.health_restarts > prev_restarts {
        out.push(Line::RestartingUnhealthy);
    }
    let cause = now.cause();

    let Some(prev) = prev else {
        // First sight: report the current lifecycle line. The initial spawns
        // happened during `bootstrap_resolved`, before `run` started ticking.
        match now.state {
            ProgramState::Starting => out.push(Line::Starting(now.pid)),
            ProgramState::Running => {
                out.push(Line::Starting(now.pid));
                out.push(Line::Running);
            }
            ProgramState::Backoff => out.push(Line::Restarting(cause)),
            ProgramState::Exited => out.push(Line::Exited(now.outcome_detail())),
            ProgramState::Fatal => out.push(fatal_line(now, cause)),
            ProgramState::Stopping => out.push(Line::Stopping),
            ProgramState::Stopped => {}
        }
        return out;
    };

    let exit_seen = now.total_exits > prev.total_exits;
    let respawned = now.pid.is_some() && now.pid != prev.pid;
    let promoted = now.state == ProgramState::Running && prev.state != ProgramState::Running;

    if exit_seen {
        match now.state {
            ProgramState::Exited => out.push(Line::Exited(now.outcome_detail())),
            ProgramState::Backoff => {
                if prev.state != ProgramState::Backoff {
                    out.push(Line::Restarting(cause.clone()));
                }
            }
            // The retry already ran inside this poll window: a >=2 attempt
            // delta means at least one Backoff was skipped.
            ProgramState::Starting | ProgramState::Running => {
                if prev.state != ProgramState::Backoff {
                    out.push(Line::Restarting(cause.clone()));
                }
            }
            ProgramState::Fatal | ProgramState::Stopping | ProgramState::Stopped => {}
        }
    }
    // Fatal is reported by its state, whether it came from retry exhaustion
    // (with an exit delta) or from a permanently unavailable dependency (no
    // exit at all).
    if now.state == ProgramState::Fatal && prev.state != ProgramState::Fatal {
        if exit_seen
            && prev.state != ProgramState::Backoff
            && now.total_exits.saturating_sub(prev.total_exits) >= 2
        {
            out.push(Line::Restarting(cause.clone()));
        }
        out.push(fatal_line(now, cause));
    }
    if respawned {
        out.push(Line::Starting(now.pid));
        if now.state == ProgramState::Running {
            out.push(Line::Running);
        }
    } else if promoted {
        out.push(Line::Running);
    }
    if now.state == ProgramState::Stopping && prev.state != ProgramState::Stopping {
        out.push(Line::Stopping);
    }
    out
}

/// One read-only snapshot of the whole state, ordered the way the terminal
/// lines must be emitted: spawn order first (startup lines), then any program
/// that never spawned, by name.
struct Snapshot {
    shutdown: bool,
    order: Vec<String>,
    programs: HashMap<String, Observed>,
}

fn snapshot(sup: &Arc<Supervisor>) -> Snapshot {
    let st = sup.state.lock().unwrap();
    let mut order: Vec<String> = st.start_order.clone();
    let mut extra: Vec<String> = st
        .programs
        .keys()
        .filter(|name| !order.contains(name))
        .cloned()
        .collect();
    extra.sort();
    order.extend(extra);
    let programs = st
        .programs
        .iter()
        .map(|(name, p)| (name.clone(), Observed::of(p)))
        .collect();
    Snapshot {
        shutdown: st.shutdown.load(Ordering::SeqCst),
        order,
        programs,
    }
}

/// True for a program a shutdown would stop (anything but terminal states).
fn is_live(now: &Observed) -> bool {
    !matches!(
        now.state,
        ProgramState::Stopped | ProgramState::Exited | ProgramState::Fatal
    )
}

/// Did this program just leave a live state for `Stopped`? `stop()` holds the
/// state lock across its blocking wait, so the `Stopping` state itself is
/// usually invisible to the renderer; the `stopping` line is reconstructed
/// here, in reverse start order (the engine's stop order).
fn is_stop_transition(prev: Option<&Observed>, now: &Observed) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    now.state == ProgramState::Stopped && is_live(prev)
}

#[derive(Default)]
struct RenderState {
    seen: HashMap<String, Observed>,
    stopping_announced: HashSet<String>,
    shutdown_seen: bool,
}

impl RenderState {
    fn poll(&mut self, sup: &Arc<Supervisor>) {
        let snap = snapshot(sup);
        if snap.shutdown && !self.shutdown_seen {
            self.shutdown_seen = true;
            // Best-effort promptness: if the poll wins the race against the
            // engine's stop loop, announce the stop lines right away. When
            // it loses (usual), the `Stopped` transitions below cover them.
            for name in snap.order.iter().rev() {
                if let Some(now) = snap.programs.get(name)
                    && is_live(now)
                    && self.stopping_announced.insert(name.clone())
                {
                    eprintln!("{}", Line::Stopping.render(name));
                }
            }
        }
        let mut lines: Vec<(&str, Line)> = Vec::new();
        let mut stops: Vec<(&str, Line)> = Vec::new();
        for name in &snap.order {
            let Some(now) = snap.programs.get(name) else {
                continue;
            };
            let prev = self.seen.get(name);
            let mut events = derive(prev, now);
            lines.extend(events.drain(..).map(|line| (name.as_str(), line)));
            if is_stop_transition(prev, now) && self.stopping_announced.insert(name.clone()) {
                stops.push((name.as_str(), Line::Stopping));
            }
        }
        for (name, line) in lines {
            eprintln!("{}", line.render(name));
        }
        // The engine stops programs in reverse start order; the reconstructed
        // lines follow the same order.
        for (name, line) in stops.into_iter().rev() {
            eprintln!("{}", line.render(name));
        }
        for name in &snap.order {
            if let Some(now) = snap.programs.get(name) {
                self.seen.insert(name.clone(), now.clone());
            }
        }
    }
}

/// The terminal renderer: a read-only thread that diffs [`SupervisorState`]
/// every [`RENDER_POLL`] and prints the historical `[<名>] …` lifecycle
/// lines. Per-line program output stays with the `ManagedProgram` line
/// handler, so state lines never mix into the programs' stdout.
pub struct Renderer {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Renderer {
    /// Start the renderer. The first observation runs on the caller thread
    /// right after `bootstrap_resolved`, so the initial `starting (pid …)`
    /// lines cannot race the supervisor loop.
    pub fn spawn(sup: Arc<Supervisor>) -> Renderer {
        let stop = Arc::new(AtomicBool::new(false));
        let mut state = RenderState::default();
        state.poll(&sup);
        let stop2 = Arc::clone(&stop);
        let handle = match std::thread::Builder::new()
            .name("dev-render".into())
            .spawn(move || {
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(RENDER_POLL);
                    if stop2.load(Ordering::SeqCst) {
                        break;
                    }
                    state.poll(&sup);
                }
                // Final pass: the shutdown stop lines land here when the
                // engine held the lock for the whole stop sequence.
                state.poll(&sup);
            }) {
            Ok(handle) => Some(handle),
            Err(e) => {
                eprintln!("ak: warning: cannot start the terminal renderer: {e}");
                None
            }
        };
        Renderer { stop, handle }
    }

    /// Stop and flush: the final pass runs before the thread returns, so the
    /// last states (`stopping`, `exited`, `fatal`) are not lost at exit.
    pub fn finish(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// -- dev console -------------------------------------------------------------

/// The embedded console of one `ak dev` run: bound on a system-assigned
/// loopback port with a fresh per-run token, closed when the run ends.
pub struct DevConsole {
    stop: Arc<WebuiLifecycle>,
    handle: Option<JoinHandle<Result<()>>>,
}

impl DevConsole {
    /// Serve the console next to the programs (`webui-api`: the same router,
    /// projections, WS frames and action executor as the daemon host). Any
    /// failure — token generation, thread, bind — only warns: the program run
    /// and the exit code are never affected (design D6).
    pub fn start(sup: &Arc<Supervisor>, open: bool) -> Option<DevConsole> {
        let token = match web::generate_console_token() {
            Ok(token) => token,
            Err(e) => {
                eprintln!("ak: warning: dev webui unavailable: {e}; continuing without it");
                return None;
            }
        };
        let stop = WebuiLifecycle::new();
        let (tx, rx) = mpsc::channel();
        let sup2 = Arc::clone(sup);
        let stop2 = Arc::clone(&stop);
        let token2 = token.clone();
        let handle = match std::thread::Builder::new()
            .name("dev-webui".into())
            .spawn(move || web::serve(sup2, CONSOLE_LISTEN, &token2, stop2, Some(tx)))
        {
            Ok(handle) => handle,
            Err(e) => {
                eprintln!("ak: warning: dev webui unavailable: {e}; continuing without it");
                return None;
            }
        };
        match rx.recv_timeout(CONSOLE_BIND_WAIT) {
            Ok(Ok(bound)) => {
                let url = console_url(&bound, &token);
                eprintln!("ak: dev webui: {url}");
                if open {
                    try_open(&url);
                }
                Some(DevConsole {
                    stop,
                    handle: Some(handle),
                })
            }
            Ok(Err(e)) => {
                eprintln!("ak: warning: dev webui unavailable: {e:#}; continuing without it");
                let _ = handle.join();
                None
            }
            Err(_) => {
                // Slow bind (rare): keep serving, but the run must not wait
                // any longer; the URL is simply missing.
                eprintln!("ak: warning: dev webui is still binding; continuing without its URL");
                Some(DevConsole {
                    stop,
                    handle: Some(handle),
                })
            }
        }
    }

    /// Stop the console and wait (bounded) for its thread, then leave the
    /// process. A thread that does not finish within the budget is detached;
    /// the process exit closes its socket anyway.
    pub fn stop_and_join(self) {
        self.stop.stop();
        let Some(handle) = self.handle else {
            return;
        };
        let deadline = Instant::now() + CONSOLE_JOIN_BUDGET;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

/// The bootstrap URL printed by the dev host: `?token=` lets the SPA exchange
/// the per-run token for a session cookie and strip it from the address bar.
fn console_url(bound: &str, token: &str) -> String {
    format!("http://{bound}/?token={token}")
}

/// Best-effort browser open: a failure only warns, and a blocked launcher
/// runs on its own thread so it can never delay the program run. A headless
/// session skips the attempt entirely (the URL was just printed, and the
/// open itself could only fail) but says why on the line right after the URL:
/// this call is synchronous, so the order is fixed without a race
/// (foreground-run spec: 无图形会话时说明原因). `--no-open` never reaches
/// here, so that path stays silent.
fn try_open(url: &str) {
    if !crate::webui_open::gui_available() {
        eprintln!("{}", crate::webui_open::dev_no_gui_hint());
        return;
    }
    let url = url.to_string();
    let spawned = std::thread::Builder::new()
        .name("dev-browser".into())
        .spawn(move || {
            if let Err(e) = crate::webui_open::open_url(&url) {
                eprintln!("ak: warning: could not open the console URL: {e:#}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("ak: warning: could not open the console URL: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The elevation gate is a pure function: only uid 0 is refused.
    #[test]
    fn elevation_gate_rejects_only_root() {
        assert!(elevation_rejected(0));
        assert!(!elevation_rejected(1));
        assert!(!elevation_rejected(1000));
        assert!(!elevation_rejected(u32::MAX));
    }

    fn input(outcome: ExitOutcome, expected: &[i32], fatal: bool) -> ExitInput<'_> {
        ExitInput {
            outcome,
            expected,
            fatal,
        }
    }

    /// Single-program passthrough: exit code, 128+signal, fatal → 1.
    #[test]
    fn single_program_exit_is_passed_through() {
        assert_eq!(
            summarize_exit(true, &[input(ExitOutcome::Code(0), &[0], false)]),
            0
        );
        assert_eq!(
            summarize_exit(true, &[input(ExitOutcome::Code(3), &[0], false)]),
            3
        );
        assert_eq!(
            summarize_exit(true, &[input(ExitOutcome::Signalled(9), &[0], false)]),
            137
        );
        assert_eq!(
            summarize_exit(true, &[input(ExitOutcome::Code(9), &[0], true)]),
            1
        );
        assert_eq!(summarize_exit(true, &[]), 0);
    }

    /// Multi-program: 0 only when every outcome is expected; 1 otherwise
    /// (non-expected code, signal death, or fatal). 3 is never produced.
    #[test]
    fn multi_program_exit_requires_every_code_expected() {
        assert_eq!(
            summarize_exit(
                false,
                &[
                    input(ExitOutcome::Code(0), &[0], false),
                    input(ExitOutcome::Code(7), &[0, 7], false),
                ]
            ),
            0
        );
        assert_eq!(
            summarize_exit(
                false,
                &[
                    input(ExitOutcome::Code(0), &[0], false),
                    input(ExitOutcome::Code(1), &[0], false),
                ]
            ),
            1
        );
        assert_eq!(
            summarize_exit(
                false,
                &[
                    input(ExitOutcome::Code(0), &[0], false),
                    input(ExitOutcome::Signalled(15), &[0], false),
                ]
            ),
            1
        );
        assert_eq!(
            summarize_exit(
                false,
                &[
                    input(ExitOutcome::Code(0), &[0], false),
                    input(ExitOutcome::Code(0), &[0], true),
                ]
            ),
            1
        );
        // The passthrough code 3 of a single program is legitimate; the
        // multi-program summary never is 3 even when a program exited 3.
        assert_eq!(
            summarize_exit(
                false,
                &[
                    input(ExitOutcome::Code(3), &[0], false),
                    input(ExitOutcome::Code(0), &[0], false),
                ]
            ),
            1
        );
    }

    #[test]
    fn outcome_maps_shutdown_and_fatal() {
        let dir = std::env::temp_dir().join(format!("ak-fg-{}", std::process::id()));
        let sup = Supervisor::new_for(
            crate::supervisor::Host::Dev,
            crate::config::DaemonConfig::default(),
            &dir,
        )
        .expect("dev supervisor");
        let st = sup.state.lock().unwrap();
        assert_eq!(exit_code(RunOutcome::Fatal, false, &st, true), 1);
        assert_eq!(exit_code(RunOutcome::Shutdown, true, &st, true), 130);
        assert_eq!(exit_code(RunOutcome::Shutdown, false, &st, true), 1);
        // No programs: the natural summary is trivially 0.
        assert_eq!(exit_code(RunOutcome::AllTerminal, false, &st, true), 0);
    }

    fn obs(state: ProgramState) -> Observed {
        Observed {
            state,
            pid: None,
            total_exits: 0,
            health_trips: 0,
            health_restarts: 0,
            outcome: ExitOutcome::None,
            error: None,
            fatal: None,
        }
    }

    fn running(pid: u32) -> Observed {
        Observed {
            state: ProgramState::Running,
            pid: Some(pid),
            ..obs(ProgramState::Running)
        }
    }

    fn render_all(lines: &[Line], name: &str) -> Vec<String> {
        lines.iter().map(|l| l.render(name)).collect()
    }

    /// The first observation reports the initial spawn in the historical
    /// two-line shape (`starting (pid …)` then `running` for `startsecs = 0`
    /// programs promoted before the first poll).
    #[test]
    fn first_sight_reports_starting_then_running() {
        let lines = derive(None, &running(41));
        assert_eq!(
            render_all(&lines, "web"),
            ["[web] starting (pid 41)", "[web] running"]
        );
        let lines = derive(None, &obs(ProgramState::Stopped));
        assert!(
            lines.is_empty(),
            "nothing to announce for a never-started program"
        );
    }

    /// A quiet `running` program produces no repeated lines.
    #[test]
    fn unchanged_state_is_silent() {
        let prev = running(41);
        assert!(derive(Some(&prev), &running(41)).is_empty());
    }

    /// `starting` → `running` is one line, not two.
    #[test]
    fn promotion_reports_running_once() {
        let mut prev = obs(ProgramState::Starting);
        prev.pid = Some(41);
        assert_eq!(
            render_all(&derive(Some(&prev), &running(41)), "api"),
            ["[api] running"]
        );
    }

    /// A clean exit reports the outcome detail.
    #[test]
    fn exit_reports_the_outcome() {
        let prev = running(41);
        let now = Observed {
            state: ProgramState::Exited,
            pid: None,
            total_exits: 1,
            outcome: ExitOutcome::Code(0),
            ..obs(ProgramState::Exited)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            ["[api] exited (exit code 0)"]
        );
    }

    /// A retry window observed directly prints the historical form.
    #[test]
    fn backoff_reports_the_restart_cause() {
        let prev = running(41);
        let now = Observed {
            state: ProgramState::Backoff,
            pid: None,
            total_exits: 1,
            outcome: ExitOutcome::Code(3),
            ..obs(ProgramState::Backoff)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            ["[api] restarting (exit code 3)"]
        );
    }

    /// A spawn failure carries its reason into the retry line (task 1.1).
    #[test]
    fn backoff_reports_the_spawn_error() {
        let prev = obs(ProgramState::Starting);
        let now = Observed {
            state: ProgramState::Backoff,
            pid: None,
            total_exits: 1,
            error: Some("spawn error: No such file (os error 2)".to_string()),
            ..obs(ProgramState::Backoff)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            ["[api] restarting (spawn error: No such file (os error 2))"]
        );
    }

    /// A retry that ran entirely between two polls is reconstructed from the
    /// attempt counter so the retry line is not lost.
    #[test]
    fn missed_retry_is_reconstructed_from_the_attempt_count() {
        let prev = Observed {
            total_exits: 0,
            ..running(41)
        };
        let now = Observed {
            state: ProgramState::Fatal,
            pid: None,
            total_exits: 2,
            outcome: ExitOutcome::Code(3),
            fatal: Some("start failed 2 times (budget 1)".to_string()),
            ..obs(ProgramState::Fatal)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            [
                "[api] restarting (exit code 3)",
                "[api] fatal: start failed 2 times (budget 1) (exit code 3)"
            ]
        );
    }

    /// A direct fatal (no retry budget) prints only the fatal line.
    #[test]
    fn direct_fatal_has_no_retry_line() {
        let prev = obs(ProgramState::Starting);
        let now = Observed {
            state: ProgramState::Fatal,
            pid: None,
            total_exits: 1,
            error: Some("spawn error: denied".to_string()),
            fatal: Some("start failed 1 times (budget 0)".to_string()),
            ..obs(ProgramState::Fatal)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            ["[api] fatal: start failed 1 times (budget 0) (spawn error: denied)"]
        );
    }

    /// A dependency-only fatal keeps its reason and does not repeat the
    /// dependent's own (nonexistent) spawn cause.
    #[test]
    fn dependency_fatal_keeps_only_its_reason() {
        let prev = obs(ProgramState::Stopped);
        let now = Observed {
            state: ProgramState::Fatal,
            fatal: Some("dependencies unavailable: api (fatal: spawn error)".to_string()),
            ..obs(ProgramState::Fatal)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "worker"),
            ["[worker] fatal: dependencies unavailable: api (fatal: spawn error)"]
        );
    }

    /// Fatal clears a restart the same way as a crash.
    #[test]
    fn max_restart_fatal_reports_the_end() {
        let prev = running(41);
        let now = Observed {
            state: ProgramState::Fatal,
            pid: None,
            total_exits: 1,
            outcome: ExitOutcome::Code(9),
            fatal: Some("exceeded max_restarts (1)".to_string()),
            ..obs(ProgramState::Fatal)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            ["[api] fatal: exceeded max_restarts (1) (exit code 9)"]
        );
    }

    /// A restart with a new pid reports the new spawn (and `running` when the
    /// promotion already happened), like the historical loop did.
    #[test]
    fn respawn_reports_the_new_pid() {
        let prev = running(41);
        let now = Observed {
            total_exits: 1,
            outcome: ExitOutcome::Code(3),
            ..running(42)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            [
                "[api] restarting (exit code 3)",
                "[api] starting (pid 42)",
                "[api] running"
            ]
        );
    }

    /// The health trip counters reconstruct `unhealthy` and the restart line
    /// even though `stop()` has already cleared the flags.
    #[test]
    fn health_trips_reconstruct_the_unhealthy_lines() {
        let prev = Observed {
            health_trips: 0,
            health_restarts: 0,
            ..running(41)
        };
        let now = Observed {
            pid: Some(42),
            health_trips: 1,
            health_restarts: 1,
            ..running(42)
        };
        assert_eq!(
            render_all(&derive(Some(&prev), &now), "api"),
            [
                "[api] unhealthy",
                "[api] restarting (unhealthy)",
                "[api] starting (pid 42)",
                "[api] running"
            ]
        );
    }

    /// `stop_timeout` masking: a live program observed as `Stopped` is a stop
    /// transition, which the renderer announces as `stopping`.
    #[test]
    fn live_to_stopped_is_a_stop_transition() {
        let prev = running(41);
        let now = obs(ProgramState::Stopped);
        assert!(
            derive(Some(&prev), &now).is_empty(),
            "no state line for Stopped"
        );
        assert!(is_stop_transition(Some(&prev), &now));
        assert!(
            !is_stop_transition(None, &now),
            "first sight never announces a stop"
        );
        assert!(!is_stop_transition(Some(&obs(ProgramState::Exited)), &now));
    }

    #[test]
    fn console_url_carries_the_token_and_loopback_port() {
        let url = console_url("127.0.0.1:43210", "abc");
        assert_eq!(url, "http://127.0.0.1:43210/?token=abc");
        assert!(!url.contains("0.0.0.0"));
    }
}
