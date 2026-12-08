//! `ak dev`: run an app declaration in this terminal as the current user,
//! with no daemon (add-foreground-run D1/D5).
//!
//! This module is the thin shell around [`ManagedProgram`]: ordering,
//! dependency readiness, health scheduling, signal handling, output
//! forwarding and exit-code summarization. The seven-state machine, start
//! retries, restart policies and backoff all stay in `program.rs` — there is
//! exactly one implementation of those policies.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::config::ResolvedApp;
use crate::health;
use crate::program::{ExitOutcome, LineHandler, ManagedProgram, ProgramState, SpawnMode};
use crate::pump::Stream;

/// `ak dev` exits with this code after a signal-driven shutdown (design D7).
const EXIT_SIGNALLED: i32 = 130;
/// `ak dev` exits with this code when a program enters `fatal`.
const EXIT_FATAL: i32 = 1;
/// Poll cadence of the foreground loop. Short enough that `Ctrl+C` reacts
/// promptly without busy-waiting.
const TICK: Duration = Duration::from_millis(50);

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

/// One program in the foreground run: its [`ManagedProgram`] plus the little
/// bookkeeping the orchestrator needs.
struct Slot {
    program: ManagedProgram,
    name: String,
    exit_codes: Vec<i32>,
    /// Spawn was requested at least once. Until then the program waits for
    /// its dependencies.
    started: bool,
    /// Last state a lifecycle event was emitted for.
    last_state: ProgramState,
}

/// Why the foreground loop ended.
enum RunResult {
    /// Every program reached a terminal state on its own.
    Natural,
    /// A program became `fatal` (design D7: stop the rest, exit 1).
    Fatal,
    /// A termination signal arrived (design D7: stop the rest, exit 130).
    Signalled,
}

/// Run the whole declaration in the foreground. Returns the process exit code
/// (0, 1, 128+signal or a single-program passthrough); the caller exits.
pub fn run(app: ResolvedApp) -> Result<i32> {
    let priority = app.priority;
    let programs = app.programs;
    if programs.is_empty() {
        bail!("the declaration has no programs to run");
    }
    let single = programs.len() == 1;
    let mode = if single {
        SpawnMode::DevDirect
    } else {
        SpawnMode::DevPrefixed
    };

    // Install the signal handlers before spawning anything, so the first
    // program cannot outlive the launcher's Ctrl+C handling.
    let shutdown = Arc::new(AtomicBool::new(false));
    install_stop_signals(shutdown.clone())?;

    let mut slots: Vec<Slot> = programs
        .into_iter()
        .map(|def| {
            let name = def.name.clone();
            let exit_codes = def.exit_codes.clone();
            let mut program = ManagedProgram::new(def, PathBuf::new(), 1).with_spawn_mode(mode);
            if mode == SpawnMode::DevPrefixed {
                // The line handlers start one thread per stream; the shared
                // echo target serializes whole prefixed lines.
                let prefix = name.clone();
                let handler: LineHandler =
                    Arc::new(move |stream, line| emit_prefixed(stream, &prefix, line));
                program = program.with_line_handler(handler);
            }
            Slot {
                program,
                name,
                exit_codes,
                started: false,
                last_state: ProgramState::Stopped,
            }
        })
        .collect();

    // Health probing: reuse `health.rs` and its cadence. Results ride a
    // channel back to the loop, which owns all state mutation.
    let (health_tx, health_rx) = mpsc::channel::<(String, bool)>();
    spawn_health_checker(&slots, health_tx)?;

    let mut start_order: Vec<String> = Vec::new();
    let result = loop {
        if shutdown.load(Ordering::SeqCst) {
            break RunResult::Signalled;
        }
        drain_health(&health_rx, &mut slots);
        let now = Instant::now();
        for slot in &mut slots {
            slot.program.tick(now);
            emit_transition(slot);
        }
        // A dependency that exited without running again or went fatal makes
        // its dependents permanently unavailable (design D5 / task 2.6).
        fatalize_unavailable(&mut slots);
        for slot in &mut slots {
            emit_transition(slot);
        }
        if slots
            .iter()
            .any(|s| s.program.state() == ProgramState::Fatal)
        {
            break RunResult::Fatal;
        }
        start_eligible(&mut slots, priority, &mut start_order);
        if all_done(&slots) {
            break RunResult::Natural;
        }
        std::thread::sleep(TICK);
    };

    match result {
        RunResult::Signalled => {
            stop_all_reverse(&mut slots, &start_order);
            Ok(EXIT_SIGNALLED)
        }
        RunResult::Fatal => {
            stop_all_reverse(&mut slots, &start_order);
            Ok(EXIT_FATAL)
        }
        RunResult::Natural => Ok(exit_summary(&slots, single)),
    }
}

/// Register one health probe per declared check. The checker thread lives as
/// long as the process; `ak dev` exits the process, which ends it.
fn spawn_health_checker(slots: &[Slot], tx: mpsc::Sender<(String, bool)>) -> Result<()> {
    let mut tasks: HashMap<String, health::HealthTask> = HashMap::new();
    for slot in slots {
        if let Some(check) = &slot.program.def.health {
            tasks.insert(
                slot.name.clone(),
                health::HealthTask {
                    check: check.clone(),
                },
            );
        }
    }
    if tasks.is_empty() {
        return Ok(());
    }
    let tasks = Arc::new(Mutex::new(tasks));
    std::thread::Builder::new()
        .name("dev-health".into())
        .spawn(move || {
            health::checker_loop(tasks, move |name, ok| {
                let _ = tx.send((name, ok));
            });
        })
        .context("failed to spawn the foreground health checker")?;
    Ok(())
}

/// Apply every queued probe result, emitting the unhealthy/restart events.
/// A `restart_on_unhealthy` trip reuses `stop` + `spawn`, i.e. the same state
/// machine and backoff as a crash.
fn drain_health(rx: &Receiver<(String, bool)>, slots: &mut [Slot]) {
    while let Ok((name, ok)) = rx.try_recv() {
        let Some(slot) = slots.iter_mut().find(|s| s.name == name) else {
            continue;
        };
        let was_unhealthy = slot.program.unhealthy();
        let restart = slot.program.record_health(ok, Instant::now());
        if !was_unhealthy && slot.program.unhealthy() {
            eprintln!("[{}] unhealthy", slot.name);
        }
        if restart {
            eprintln!("[{}] restarting (unhealthy)", slot.name);
            slot.program.stop();
            slot.program.spawn();
            emit_transition(slot);
        }
    }
}

/// Spawn every program whose dependencies are ready, walking the priority
/// order. A dependent waits until its dependency is `running` and, for a
/// health-checked dependency, health-confirmed. Every program is started,
/// including `restart = "no"` (design D3).
fn start_eligible(slots: &mut [Slot], priority: i32, start_order: &mut Vec<String>) {
    loop {
        let mut order: Vec<usize> = (0..slots.len()).filter(|&i| !slots[i].started).collect();
        order.sort_by_key(|&i| (priority, slots[i].name.clone()));
        let mut progress = false;
        for i in order {
            if slots[i].started {
                continue;
            }
            let deps = slots[i].program.def.depends_on.clone();
            if deps.iter().all(|dep| dependency_ready(slots, dep)) {
                slots[i].program.spawn();
                slots[i].started = true;
                emit_transition(&mut slots[i]);
                start_order.push(slots[i].name.clone());
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
}

/// Is `dep` running and (when it has a health check) health-confirmed?
fn dependency_ready(slots: &[Slot], dep: &str) -> bool {
    slots.iter().find(|s| s.name == dep).is_some_and(|slot| {
        slot.started
            && slot.program.state() == ProgramState::Running
            && slot.program.health_confirmed()
    })
}

/// Fatalize waiting programs whose dependency can never come up (it exited
/// for good or is already fatal / not declared).
fn fatalize_unavailable(slots: &mut [Slot]) {
    let mut updates: Vec<(usize, String)> = Vec::new();
    for i in 0..slots.len() {
        if slots[i].started || slots[i].program.state() != ProgramState::Stopped {
            continue;
        }
        for dep in slots[i].program.def.depends_on.clone() {
            let reason = match slots.iter().find(|s| s.name == dep) {
                None => Some(format!("{dep} (not in this declaration)")),
                Some(d) => match d.program.state() {
                    ProgramState::Fatal => Some(format!(
                        "{dep} (fatal: {})",
                        d.program.fatal_reason().unwrap_or("unknown")
                    )),
                    ProgramState::Exited => Some(format!("{dep} exited")),
                    _ => None,
                },
            };
            if let Some(reason) = reason {
                updates.push((i, reason));
                break;
            }
        }
    }
    for (i, reason) in updates {
        slots[i].program.mark_dependency_fatal(reason);
    }
}

/// True when every program has reached a terminal state and no program is
/// still waiting to be started.
fn all_done(slots: &[Slot]) -> bool {
    slots.iter().all(|slot| {
        let state = slot.program.state();
        (slot.started || state == ProgramState::Fatal)
            && matches!(state, ProgramState::Exited | ProgramState::Fatal)
    })
}

/// Stop every started program in reverse start order (design D5/D7). A
/// program still in backoff has its restart cancelled by `stop`.
fn stop_all_reverse(slots: &mut [Slot], start_order: &[String]) {
    for name in start_order.iter().rev() {
        let Some(slot) = slots.iter_mut().find(|s| s.name == *name) else {
            continue;
        };
        if !matches!(
            slot.program.state(),
            ProgramState::Exited | ProgramState::Fatal
        ) {
            eprintln!("[{}] stopping", slot.name);
            slot.program.stop();
            slot.last_state = ProgramState::Stopped;
        }
    }
    // Safety net: a started program absent from `start_order` (it cannot
    // normally happen) is still stopped rather than leaked.
    for slot in slots.iter_mut() {
        if slot.started
            && !matches!(
                slot.program.state(),
                ProgramState::Stopped | ProgramState::Exited | ProgramState::Fatal
            )
        {
            slot.program.stop();
            slot.last_state = ProgramState::Stopped;
        }
    }
}

/// Emit a lifecycle event (stderr) whenever a program's state changes.
fn emit_transition(slot: &mut Slot) {
    let state = slot.program.state();
    if state == slot.last_state {
        return;
    }
    slot.last_state = state;
    match state {
        ProgramState::Starting => match slot.program.pid() {
            Some(pid) => eprintln!("[{}] starting (pid {pid})", slot.name),
            None => eprintln!("[{}] starting", slot.name),
        },
        ProgramState::Running => eprintln!("[{}] running", slot.name),
        ProgramState::Backoff => {
            let mut line = format!("[{}] restarting", slot.name);
            if let Some(cause) = failure_cause(&slot.program) {
                line.push_str(&format!(" ({cause})"));
            }
            eprintln!("{line}");
        }
        ProgramState::Exited => {
            let detail = describe_outcome(slot.program.last_outcome());
            eprintln!("[{}] exited ({detail})", slot.name);
        }
        ProgramState::Fatal => {
            let reason = slot.program.fatal_reason().unwrap_or("unknown");
            let mut line = format!("[{}] fatal: {reason}", slot.name);
            // A dependency-only fatal already carries its own reason.
            if !reason.starts_with("dependencies unavailable:")
                && let Some(cause) = failure_cause(&slot.program)
            {
                line.push_str(&format!(" ({cause})"));
            }
            eprintln!("{line}");
        }
        ProgramState::Stopping => eprintln!("[{}] stopping", slot.name),
        ProgramState::Stopped => {}
    }
}

fn describe_outcome(outcome: ExitOutcome) -> String {
    match outcome {
        ExitOutcome::Code(code) => format!("exit code {code}"),
        ExitOutcome::Signalled(sig) => format!("signal {sig}"),
        ExitOutcome::None => "no child".to_string(),
    }
}

/// The most recent unambiguous failure cause: a recorded start error (spawn
/// or sandbox preparation) wins over the exit outcome, because a failed spawn
/// produces no child outcome at all.
fn failure_cause(program: &ManagedProgram) -> Option<String> {
    if let Some(error) = program.last_exit_error() {
        return Some(error.to_string());
    }
    match program.last_outcome() {
        ExitOutcome::Code(code) => Some(format!("exit code {code}")),
        ExitOutcome::Signalled(sig) => Some(format!("signal {sig}")),
        ExitOutcome::None => None,
    }
}

/// Forward one complete line with the `[<name>] ` prefix, serialized per
/// whole line by the stream lock (design D6).
fn emit_prefixed(stream: Stream, name: &str, line: &str) {
    match stream {
        Stream::Out => {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "[{name}] {line}");
        }
        Stream::Err => {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "[{name}] {line}");
        }
    }
}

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

fn exit_summary(slots: &[Slot], single: bool) -> i32 {
    let inputs: Vec<ExitInput<'_>> = slots
        .iter()
        .map(|slot| ExitInput {
            outcome: slot.program.last_outcome(),
            expected: &slot.exit_codes,
            fatal: slot.program.state() == ProgramState::Fatal,
        })
        .collect();
    summarize_exit(single, &inputs)
}

/// Install the platform's termination-signal handler. One delivery is enough
/// to start the shutdown; repeated deliveries only set the same flag, so the
/// shutdown is idempotent (design D7).
fn install_stop_signals(shutdown: Arc<AtomicBool>) -> Result<()> {
    #[cfg(unix)]
    {
        crate::shutdown_signal::install_signals(
            &crate::shutdown_signal::FOREGROUND_SIGNALS,
            move || {
                shutdown.store(true, Ordering::SeqCst);
            },
        )
    }
    #[cfg(not(unix))]
    {
        // `ctrlc` covers both Ctrl+C and Ctrl+Break on Windows.
        ctrlc::set_handler(move || {
            shutdown.store(true, Ordering::SeqCst);
        })
        .context("failed to install the Ctrl+C / Ctrl+Break handler")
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
}
