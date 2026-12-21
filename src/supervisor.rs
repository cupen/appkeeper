//! The supervisor: shared state, the command-driven main loop, ordered
//! startup, per-app reload and shutdown orchestration.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};

use crate::config::{self, DaemonConfig, ResolvedApp, ResolvedProgram, WebuiTokenMode};
use crate::health;
use crate::program::{ManagedProgram, ProgramState};
use crate::pump;
use crate::registry;

pub type Reply = std::sync::mpsc::Sender<Result<String>>;

/// Reply channel for the structured removal result (guard-remove-until-stopped).
pub type RemoveReply = std::sync::mpsc::Sender<std::result::Result<RemoveOutcome, RemoveError>>;

/// Reply channel for the structured ad-hoc results (run-daemon-first D3/D5).
pub type AdhocUpReply = std::sync::mpsc::Sender<std::result::Result<AdhocUpResult, AdhocUpError>>;
pub type AdhocCommitReply = std::sync::mpsc::Sender<Result<AdhocCommitResult>>;
pub type AdhocAbortReply = std::sync::mpsc::Sender<Result<String>>;

/// A temporary app definition handed to the daemon by `ak run`'s ad-hoc
/// forms. The CLI resolves the command to an absolute path first; the daemon
/// re-validates and renders the config itself (run-daemon-first D3).
#[derive(Debug, Clone)]
pub struct AdhocSpec {
    /// Explicit `--id`; `None` means "derive from the command stem".
    pub name: Option<String>,
    /// Command first token, already resolved to an absolute path by the CLI.
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub work_dir: Option<PathBuf>,
    /// `--desc` (the request-body key stays `description`, design D10).
    pub desc: Option<String>,
    pub restart: Option<crate::config::RestartPolicy>,
    pub restart_backoff: Option<f64>,
    /// Optional health check (`http(s)://` | `tcp://host:port` | an exec
    /// command line) so the streaming-progress scenario is reachable.
    pub health_check: Option<String>,
    /// `--restart=no`: no startup judgement, register only (D8).
    pub register_only: bool,
    /// `--force`: overwrite an existing same-name registration (refuse-run-
    /// existing-app D4/D5). Without it a same-name submission is a 409 conflict.
    pub force: bool,
}

/// A staged (started but not yet persisted) app (run-daemon-first D1;
/// add-compose-up D4 extends it to the multi-program compose pipeline).
#[derive(Debug, Clone)]
pub struct StagedApp {
    pub app: String,
    /// The programs spawned for this staged app, in spawn order (run stages
    /// exactly one; `compose up` stages the whole declaration). Abort stops
    /// them in reverse.
    pub programs: Vec<String>,
    /// Rendered config text, ready to be written to the target record.
    pub text: String,
    /// The target registration file (`app_dir[/adhoc]/<name>.toml`).
    pub target: PathBuf,
    /// The placeholder written at stage time. Kept for diagnosis on partial
    /// failure and used by tests to assert the staged path.
    #[allow(dead_code)]
    pub placeholder: PathBuf,
    /// Which record area this staging commits into — the commit/abort paths
    /// are shared by the run and compose pipelines and pick the placeholder
    /// and target paths from it.
    pub origin: registry::Origin,
    /// Resolved definition, merged into detection so the program survives
    /// periodic rescans while staged.
    pub resolved: ResolvedApp,
    /// True once the record was committed (rename done).
    pub committed: bool,
}

/// Why an `AdhocUp` was refused without starting anything.
#[derive(Debug)]
pub enum AdhocUpError {
    /// The name (or program name) collides / is invalid / is the reserved
    /// `all` keyword.
    Validation(String),
    /// A same-name app already exists (registered record on disk, in-memory
    /// app or a program owned by that app) and `--force` was not given. Zero
    /// side effects: nothing written, nothing started or stopped
    /// (refuse-run-existing-app D3).
    Conflict(String),
    /// The placeholder could not be established: nothing started (D2).
    Stage(String),
}

impl std::fmt::Display for AdhocUpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdhocUpError::Validation(m) | AdhocUpError::Conflict(m) | AdhocUpError::Stage(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for AdhocUpError {}

impl AdhocUpError {
    /// The HTTP status a validation failure maps to: an invalid definition or a
    /// name owned by ANOTHER app is a 400; a same-name conflict and any other
    /// state conflict is a 409 (refuse-run-existing-app D3).
    pub fn http_status(&self) -> u16 {
        match self {
            AdhocUpError::Validation(_) => 400,
            AdhocUpError::Conflict(_) => 409,
            AdhocUpError::Stage(_) => 500,
        }
    }

    /// The startup phase that failed, for the structured error reply.
    pub fn phase(&self) -> &'static str {
        match self {
            AdhocUpError::Validation(_) => "validation",
            AdhocUpError::Conflict(_) => "conflict",
            AdhocUpError::Stage(_) => "stage",
        }
    }
}

/// Successful `AdhocUp`: the program is spawned and staged, not yet persisted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdhocUpResult {
    pub app: String,
    pub program: String,
    /// The registration file the commit will produce.
    pub config_path: String,
    pub pid: Option<u32>,
    /// Upper bound (seconds) the caller should wait before giving up (D5).
    pub estimate_secs: f64,
    /// True when the program declares a health check (the endpoint streams an
    /// extra waiting frame; D5).
    pub has_health: bool,
    /// `--restart=no`: no startup judgement; the endpoint commits directly.
    pub register_only: bool,
    /// True when the definition was already staged/started by an earlier run
    /// whose commit failed: the CLI must ask before re-committing (D4).
    pub residual: bool,
    /// True when `--force` was given and the newly rendered config is
    /// byte-identical to the record on disk: nothing was written, nothing was
    /// started or stopped. `pid` is the existing one, if any
    /// (refuse-run-existing-app D6).
    pub unchanged: bool,
    /// True when the record is ALREADY on disk by the time this result is
    /// returned: the `--force` overwrite path landed it atomically before any
    /// startup judgement, so the caller MUST NOT run the commit step again
    /// (there is no placeholder / staged entry) (refuse-run-existing-app D7).
    pub landed: bool,
    /// True for every run product: the record is a standalone program in
    /// `app_dir/adhoc/`, not an app (add-standalone-programs D2/D8).
    #[serde(default)]
    pub standalone: bool,
    /// True when no `--id` was given and the command stem was already
    /// taken, so the daemon registered `<stem>-N` instead (D4/D8).
    #[serde(default)]
    pub auto_named: bool,
}

/// Successful `AdhocCommit`: the record is on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdhocCommitResult {
    pub app: String,
    pub program: String,
    pub config_path: String,
    pub pid: Option<u32>,
    /// True when the target already held identical content (idempotent).
    pub unchanged: bool,
    /// Partial failure: startup succeeded but the rename kept failing; the
    /// process is kept running and the full config is returned so the user can
    /// finish by hand (D4 / app-registry spec).
    pub partial: bool,
    /// Human-readable partial-failure explanation (empty when `partial` false).
    pub partial_reason: String,
    /// Complete configuration info for manual landing on partial failure.
    pub config_text: String,
}

// -- compose up (add-compose-up D2/D3/D4) ------------------------------------

pub type ComposeUpReply =
    std::sync::mpsc::Sender<std::result::Result<ComposeUpStaged, ComposeUpError>>;

/// The `POST /v1/compose/up` payload (add-compose-up D2): the declaration
/// CONTENT (never a file path — a tcp:// client and the daemon may live on
/// different machines), the base directory relative paths render against, the
/// caller's PATH for bare-command resolution, the app name and the force flag.
#[derive(Debug, Clone)]
pub struct ComposeUpRequest {
    pub name: String,
    pub content: String,
    pub base_dir: PathBuf,
    pub caller_path: Option<std::ffi::OsString>,
    pub force: bool,
    /// `-e/--env NAME=VALUE` values for `${NAME}` in the declaration text
    /// (per-invocation, never persisted).
    pub vars: BTreeMap<String, String>,
}

/// The five compose-up classifications (add-compose-up D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeClass {
    /// No same-name record: a full register-and-start.
    Fresh,
    /// The rendered snapshot is byte-identical to the top-level record.
    Identical,
    /// A same-name compose record (top level) differs from the snapshot.
    NeedsUpdate,
    /// The same-name record lives in `app_dir/adhoc/` (a run product).
    AdhocTakeover,
    /// The same-name record is an external deployment link (or hard link).
    ExternalRefused,
}

impl ComposeClass {
    pub fn as_str(self) -> &'static str {
        match self {
            ComposeClass::Fresh => "fresh",
            ComposeClass::Identical => "identical",
            ComposeClass::NeedsUpdate => "needs-update",
            ComposeClass::AdhocTakeover => "adhoc-takeover",
            ComposeClass::ExternalRefused => "external-refused",
        }
    }
}

/// One existing program of the same-name app, as the preview reports it.
#[derive(Debug, Clone, Serialize)]
pub struct ComposeProgramInfo {
    pub program: String,
    pub state: String,
    pub pid: Option<u32>,
    /// True when the program has a user stop record (in memory or persisted).
    pub user_stopped: bool,
}

/// The read-only preview a classification carries (add-compose-up D3).
#[derive(Debug, Clone)]
pub struct ComposePreview {
    pub class: ComposeClass,
    /// The existing record's path — or, for `fresh`, the target the commit
    /// would land on.
    pub record_path: PathBuf,
    /// The declared program names (sorted).
    pub declared: Vec<String>,
    /// needs-update only: a compact per-program difference summary.
    pub diff: Vec<String>,
    /// external-refused only: the `ak remove` guidance.
    pub hint: String,
    /// The existing app's program states (empty for `fresh`).
    pub programs: Vec<ComposeProgramInfo>,
    /// Non-fatal notices (e.g. a program would run as root). The CLI prints
    /// them to stderr; they never change the classification or exit code.
    pub warnings: Vec<String>,
}

/// Why a compose-up submission was refused without touching anything.
#[derive(Debug)]
pub enum ComposeUpError {
    /// Rendering/validation failed (invalid name, bad declaration,
    /// cross-app program-name conflict), or a staged same-name app is in the
    /// way. Zero side effects.
    Validation(String),
    /// `needs-update` / `adhoc-takeover` without `force`, or `external-refused`
    /// (always). Carries the preview so non-interactive clients can render the
    /// guidance (control-plane spec). Zero side effects: nothing written,
    /// nothing started or stopped.
    Conflict(Box<ComposePreview>),
    /// The placeholder could not be established / the takeover record could
    /// not be removed: nothing started (D2).
    Stage(String),
}

impl std::fmt::Display for ComposeUpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ComposeUpError::Validation(m) | ComposeUpError::Stage(m) => f.write_str(m),
            ComposeUpError::Conflict(p) => {
                write!(f, "{} (classification {})", p.hint, p.class.as_str())
            }
        }
    }
}

impl std::error::Error for ComposeUpError {}

impl ComposeUpError {
    /// The HTTP status: invalid definitions are 400, state conflicts (the
    /// confirmation-required classifications and external records) are 409,
    /// staging failures are 500.
    pub fn http_status(&self) -> u16 {
        match self {
            ComposeUpError::Validation(_) => 400,
            ComposeUpError::Conflict(_) => 409,
            ComposeUpError::Stage(_) => 500,
        }
    }

    /// The startup phase that failed, for the structured error reply.
    pub fn phase(&self) -> &'static str {
        match self {
            ComposeUpError::Validation(_) => "validation",
            ComposeUpError::Conflict(_) => "conflict",
            ComposeUpError::Stage(_) => "stage",
        }
    }

    /// The preview a conflict carries (empty for the other variants).
    pub fn preview(&self) -> Option<&ComposePreview> {
        match self {
            ComposeUpError::Conflict(p) => Some(p),
            _ => None,
        }
    }
}

/// One program the compose-up pipeline waits on (add-compose-up D4).
#[derive(Debug, Clone)]
pub struct ComposeWait {
    pub program: String,
    /// Upper bound (seconds) the caller should wait for THIS program's
    /// startup judgement (startsecs / health budget, per-program timing).
    pub estimate_secs: f64,
}

/// One program deliberately not pulled up, with the reason (notice).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComposeSkip {
    pub program: String,
    pub reason: String,
}

/// Successful `ComposeUp` (the fast validate/classify/stage/spawn turn): the
/// programs to wait on and the ones skipped. On the execute path the record
/// is only a placeholder at this point — the caller waits for every startup
/// judgement and then commits or aborts through the shared staged machinery.
#[derive(Debug, Clone)]
pub struct ComposeUpStaged {
    pub app: String,
    /// The registration file the commit will produce (the existing record for
    /// an `identical` submission).
    pub config_path: String,
    /// True when the classification was `identical`: nothing is staged and no
    /// commit follows — the waits are ensure-running pull-ups only (D5).
    pub identical: bool,
    /// True when nothing needed starting (everything already up).
    pub unchanged: bool,
    pub waits: Vec<ComposeWait>,
    pub skipped: Vec<ComposeSkip>,
    /// Non-fatal notices the CLI should print (see [`ComposePreview::warnings`]).
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Command {
    Start {
        name: String,
        reply: Option<Reply>,
    },
    Stop {
        name: String,
        reply: Option<Reply>,
    },
    Restart {
        name: String,
        reply: Option<Reply>,
    },
    /// App-level fan-out: start/stop/restart every program of one app,
    /// expanded server-side in the established ordering (actions spec).
    AppFanout {
        kind: FanoutKind,
        app: String,
        reply: Option<Reply>,
    },
    Reload {
        reply: Option<Reply>,
    },
    Apply {
        scope: ApplyScope,
        restart: bool,
        reply: Option<Reply>,
    },
    Shutdown {
        reply: Option<Reply>,
        /// Signalled by the HTTP layer once the response bytes are on the
        /// wire. The supervisor waits (bounded) on it before tearing the
        /// process down, otherwise the client can see an EOF instead of the
        /// 200 (exit 3).
        flushed: Option<std::sync::mpsc::Receiver<()>>,
    },
    /// Sent by the health checker when a program needs a restart.
    HealthRestart {
        name: String,
    },
    /// run-daemon-first D3: validate an ad-hoc definition, stage it and spawn
    /// its program. Fast and synchronous — the caller (the HTTP connection
    /// thread) does the actual waiting, never this loop.
    AdhocUp {
        spec: AdhocSpec,
        reply: AdhocUpReply,
    },
    /// run-daemon-first D3: rename the placeholder onto the real record,
    /// clear the staged entry and update the app records.
    AdhocCommit {
        name: String,
        reply: AdhocCommitReply,
    },
    /// run-daemon-first D3: stop and drop a staged program, delete the
    /// placeholder and clear the staged entry.
    AdhocAbort {
        name: String,
        reply: AdhocAbortReply,
    },
    /// add-compose-up D3/D4: the compose-up fast turn — render + validate +
    /// classify + (on the execute path) stage the placeholder and spawn the
    /// whole declaration. Fast and synchronous; the caller (the HTTP
    /// connection thread) does the multi-program startup wait and then
    /// commits or aborts through the shared staged machinery.
    ComposeUp {
        req: ComposeUpRequest,
        reply: ComposeUpReply,
    },
    /// guard-remove-until-stopped D1 / add-standalone-programs D6:
    /// unregister one app **or** one standalone program atomically — the
    /// liveness guard, the registration deletion and the state cleanup all run
    /// in this one serialized turn. Every entry point (CLI, shell, `/v1`,
    /// `/api`) enqueues this command; none of them deletes files itself.
    Remove {
        name: String,
        /// `true` = remove a standalone program record (`adhoc/<name>.toml`);
        /// `false` = remove a whole app (top-level record).
        standalone: bool,
        reply: RemoveReply,
    },
}

/// Which per-program action an app fan-out runs (actions spec: 动作层级矩阵).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanoutKind {
    Start,
    Stop,
    Restart,
}

impl FanoutKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FanoutKind::Start => "start",
            FanoutKind::Stop => "stop",
            FanoutKind::Restart => "restart",
        }
    }
}

/// One per-program line of a fan-out result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanoutStep {
    pub program: String,
    /// Human-readable per-program outcome ("started", "already running", …).
    pub result: String,
}

/// Structured result of one app fan-out. The supervisor replies with this
/// serialized; the CLI renders it via [`render_fanout`], the API returns it
/// alongside the rendered text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanoutResult {
    pub app: String,
    pub action: String,
    pub programs: Vec<FanoutStep>,
}

/// Render a fan-out result for the CLI/shell: one line per program, in the
/// order the programs were processed (start order; stop is reversed).
pub fn render_fanout(r: &FanoutResult) -> String {
    let mut out = vec![format!(
        "app[{}] {}: {} program(s)",
        r.app,
        r.action,
        r.programs.len()
    )];
    for s in &r.programs {
        out.push(format!("  {}: {}", s.program, s.result));
    }
    out.join("\n")
}

/// The structured result of one removal (guard-remove-until-stopped).
///
/// Shared verbatim by `POST /v1/programs/<name>/remove`,
/// `POST /v1/apps/<app>/remove` and their `/api/...` counterparts; the CLI
/// and shell render it, the console shows the same fields. Field names are
/// wire-stable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoveOutcome {
    pub app: String,
    /// True when the removed registration was a standalone program record
    /// (`app_dir/adhoc/<name>.toml`) rather than an app.
    #[serde(default)]
    pub standalone: bool,
    /// The registration record path that was removed
    /// (`app_dir/<app>.toml`).
    pub config_path: String,
    /// True when the record was a real file inside `app_dir`
    /// (scaffold-generated) and was deleted together with the registration.
    pub deleted_file: bool,
    /// The deployment config body kept on disk (link registrations); `None`
    /// for a generated file that was deleted.
    pub kept_config: Option<String>,
    /// True when there was no registration record left to delete (removed by
    /// hand beforehand): the runtime state and pending entries were still
    /// cleaned up, so the removal is satisfied even though nothing was
    /// deleted. No error: `apply` is not needed to finish anything.
    pub already_unregistered: bool,
    /// The programs whose entries were dropped from the runtime projection.
    pub programs: Vec<String>,
    /// Always true: removal is immediate, no `apply` is needed.
    pub applied: bool,
}

impl RemoveOutcome {
    /// One-line summary for the CLI/shell (no `apply` hint: removal already
    /// took effect).
    pub fn render(&self) -> String {
        let kind = if self.standalone {
            "standalone program"
        } else {
            "app"
        };
        if self.already_unregistered {
            format!(
                "{kind}[{}] removed (the registration record was already gone; \
                 runtime state cleaned up); no apply needed",
                self.app
            )
        } else if self.deleted_file {
            format!(
                "{kind}[{}] removed (generated config file removed: {}); no apply needed",
                self.app, self.config_path
            )
        } else {
            format!(
                "{kind}[{}] removed (deployment config kept at {}); no apply needed",
                self.app,
                self.kept_config
                    .clone()
                    .unwrap_or_else(|| self.config_path.clone())
            )
        }
    }
}

/// Why a `Remove` command was refused. The HTTP status each variant maps to
/// is fixed here so `/v1` and `/api` cannot drift apart.
#[derive(Debug)]
pub enum RemoveError {
    /// No such app is loaded or registered.
    UnknownApp(String),
    /// No such standalone program record or program is known.
    UnknownProgram(String),
    /// The target is not a removable standalone program (an app, or a program
    /// owned by an app): the program-level remove endpoint only accepts
    /// standalone records (control-plane spec; D6).
    NotStandalone(String),
    /// At least one program is running/starting/stopping/backoff; the payload
    /// carries `(program, state)` pairs sorted by name.
    Busy {
        app: String,
        blockers: Vec<(String, ProgramState)>,
    },
    /// The registration record could not be deleted; nothing was cleaned up.
    Delete(String),
}

impl RemoveError {
    pub fn http_status(&self) -> u16 {
        match self {
            RemoveError::UnknownApp(_) => 404,
            RemoveError::UnknownProgram(_) => 404,
            RemoveError::NotStandalone(_) => 400,
            RemoveError::Busy { .. } => 409,
            RemoveError::Delete(_) => 500,
        }
    }
}

impl std::fmt::Display for RemoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoveError::UnknownApp(app) => write!(f, "unknown app {app:?}"),
            RemoveError::UnknownProgram(name) => {
                write!(f, "unknown standalone program {name:?}")
            }
            RemoveError::NotStandalone(name) => write!(
                f,
                "program {name:?} is not a standalone program (programs of an app cannot be \
                 removed individually; edit the compose declaration and run `ak apply`)"
            ),
            RemoveError::Busy { app, blockers } => {
                let list = blockers
                    .iter()
                    .map(|(name, state)| format!("{name} ({state})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "app {app:?} still has live program(s): {list}; \
                     run `ak stop {app}` first, then remove"
                )
            }
            RemoveError::Delete(msg) => write!(
                f,
                "failed to remove the registration record: {msg}; \
                 the app's runtime state was not cleaned up — check the record path \
                 and GET /v1/status before retrying (an apply will not fix this)"
            ),
        }
    }
}

impl std::error::Error for RemoveError {}

/// Why a `signal` request failed; carries the HTTP status for the API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalError {
    UnknownProgram,
    NotRunning,
    Delivery(String),
}

impl SignalError {
    pub fn http_status(&self) -> u16 {
        match self {
            SignalError::UnknownProgram => 404,
            SignalError::NotRunning => 409,
            SignalError::Delivery(_) => 400,
        }
    }
}

impl std::fmt::Display for SignalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignalError::UnknownProgram => write!(f, "unknown program"),
            SignalError::NotRunning => {
                write!(f, "program is not running (no child process to signal)")
            }
            SignalError::Delivery(msg) => write!(f, "{msg}"),
        }
    }
}

/// Deliver a whitelist signal to a program's current child process. The
/// state machine is untouched (actions spec: signal 成功投递 MUST NOT 改变
/// 程序状态机); a program without a live child is an error.
pub fn signal_program(
    sup: &Supervisor,
    name: &str,
    sig: crate::platform::Signal,
) -> std::result::Result<String, SignalError> {
    let (pid, state) = {
        let st = sup.state.lock().unwrap();
        let p = st.programs.get(name).ok_or(SignalError::UnknownProgram)?;
        (
            p.pid().ok_or(SignalError::NotRunning)?,
            p.state().to_string(),
        )
    };
    crate::platform::send_signal(pid, sig).map_err(SignalError::Delivery)?;
    Ok(format!(
        "signal {} delivered to program {name} (pid {pid}, state {state})",
        sig.name()
    ))
}

/// Range an `apply` acts on: everything, one app, one program identified by
/// its owning app, or one program by its globally unique name (the unified
/// `<program>` target — app-internal and standalone alike).
#[derive(Debug, Clone)]
pub enum ApplyScope {
    All,
    App(String),
    Program(String, String),
    ProgramName(String),
}

impl ApplyScope {
    pub fn matches(&self, app: &str, program: &str) -> bool {
        match self {
            ApplyScope::All => true,
            ApplyScope::App(a) => a == app,
            ApplyScope::Program(a, p) => a == app && p == program,
            ApplyScope::ProgramName(p) => p == program,
        }
    }
}

/// The literal `all` in an apply scope is the whole-registry keyword
/// (`apply all` == bare `apply`), not an app name. `registry::add` rejects
/// registering an app named `all` so the two can never collide
/// (apply-workflow spec).
pub const ALL_KEYWORD: &str = "all";

/// Validate a run `--name` as a **program name** (add-standalone-programs D1):
/// identifier charset, non-empty, and not the reserved `all` keyword. `/` is
/// rejected by the charset — the run name is never a target expression. The
/// daemon applies this to both explicit and derived names; the CLI calls it
/// before sending the spec so a syntax error exits 2 without a round trip.
pub fn validate_standalone_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() {
        return Err("a program name must not be empty; pass --name <program>".into());
    }
    if !config::is_valid_name(name) {
        return Err(format!(
            "program name {name:?} is invalid: {}; pass --name <program>",
            config::NAME_RULE
        ));
    }
    if name == ALL_KEYWORD {
        return Err(format!(
            "program name {name:?} is reserved: `all` is the full-scope keyword; \
             pass another --name"
        ));
    }
    Ok(())
}

/// Occupancy of one candidate program name (add-standalone-programs D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occupancy {
    /// Nothing uses the name.
    Free,
    /// A registration record (top level or `adhoc/`, including dangling
    /// links), an in-memory app, or any program (of any app or standalone)
    /// already uses it.
    Taken,
    /// A staged (started but not yet persisted) record uses it: the caller
    /// must run the residual confirmation flow instead of renaming around it.
    Staged,
}

/// The chosen name for one ad-hoc submission and whether it was auto-named
/// (no `--id`, stem already taken).
struct AdhocName {
    name: String,
    auto_named: bool,
}

/// Validate apply-scope request parts against the registered apps/programs
/// and resolve them into an [`ApplyScope`]. Single source shared by
/// `/v1/apply` (server.rs) and `/api/apply` (web.rs): the `all` keyword and
/// the unknown app/program 404s must never drift apart.
///
/// `Err` carries the user-facing message ("unknown app/program ...").
pub fn resolve_apply_scope(
    sup: &Supervisor,
    app: Option<&str>,
    program: Option<&str>,
) -> Result<ApplyScope, String> {
    if app == Some(ALL_KEYWORD) {
        // `all` is the reserved full-scope keyword and never addresses a
        // real app (registry::add rejects it), so `apply all <program>`
        // has no coherent meaning — reject instead of silently ignoring
        // the program part.
        if program.is_some() {
            return Err(format!(
                "{ALL_KEYWORD:?} is the full-scope keyword and takes no program argument"
            ));
        }
        return Ok(ApplyScope::All);
    }
    let st = sup.state.lock().unwrap();
    if let Some(a) = app {
        // Loaded apps validate directly; a freshly registered app may only
        // be pending (detected on disk, not applied yet) — it is still a
        // valid target (apply-workflow: a new app's programs start when
        // they enter the apply scope). A standalone record is NOT an app and
        // must not be addressable through the app scope (D6).
        let known = st.apps.iter().any(|r| r.name == a)
            || registry::list(&st.config, &st.config_dir)
                .map(|listed| {
                    listed
                        .iter()
                        .any(|l| l.name == a && l.broken.is_none() && !l.standalone)
                })
                .unwrap_or(false);
        if !known {
            return Err(format!("unknown app {a:?}"));
        }
        if let Some(p) = program {
            let known = st
                .programs
                .get(p)
                .map(|x| x.def.owner() == Some(a))
                .unwrap_or(false);
            if !known {
                return Err(format!("unknown program {p:?}"));
            }
        }
    } else if let Some(p) = program {
        // `<program>`: the global program name addresses an app-internal or a
        // standalone program (D6). A registered-but-not-yet-loaded record is
        // still a valid target for a scoped apply.
        let in_memory = st.programs.contains_key(p);
        let on_disk = registry::list(&st.config, &st.config_dir)
            .map(|listed| {
                listed
                    .iter()
                    .filter(|l| l.broken.is_none())
                    .filter_map(|l| registry::resolve_listed(&st.config, l).ok())
                    .any(|r| r.programs.iter().any(|x| x.name == p))
            })
            .unwrap_or(false);
        if !in_memory && !on_disk {
            return Err(format!("unknown program {p:?}"));
        }
    }
    Ok(match (app, program) {
        (Some(a), Some(p)) => ApplyScope::Program(a.to_string(), p.to_string()),
        (Some(a), None) => ApplyScope::App(a.to_string()),
        (None, Some(p)) => ApplyScope::ProgramName(p.to_string()),
        _ => ApplyScope::All,
    })
}

#[derive(Clone)]
pub struct AppRecord {
    /// The app name (addressing always uses it).
    pub name: String,
    #[allow(dead_code)]
    pub path: PathBuf,
    /// `[app] desc` (configuration spec). Carried in the runtime record so the
    /// projection can serve `ps` without the client reading the local registry
    /// (control-plane spec: 缺省 ps 只看控制面投影).
    pub desc: Option<String>,
    pub priority: i32,
}

/// The persisted "user stopped" record file name inside the effective
/// persistent-state directory (harden-daemon-autostart: the State-class
/// `state_dir`, not `log_dir` and not the runtime directory).
const USER_STOPPED_FILE: &str = "state.json";

/// Load the persisted user-stop set. Missing file → empty; unreadable or
/// corrupt → warn and treat as empty (worst case: one extra pull-up).
fn load_user_stopped(state_dir: &Path) -> HashSet<String> {
    let path = state_dir.join(USER_STOPPED_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashSet::new(),
        Err(e) => {
            warn!(
                "cannot read {} ({}); treating the user-stopped set as empty",
                path.display(),
                e
            );
            return HashSet::new();
        }
    };
    #[derive(Deserialize)]
    struct State {
        #[serde(default)]
        user_stopped: Vec<String>,
    }
    match serde_json::from_str::<State>(&text) {
        Ok(s) => s.user_stopped.into_iter().collect(),
        Err(e) => {
            warn!(
                "{} is not valid state JSON ({}); treating the user-stopped set as empty",
                path.display(),
                e
            );
            HashSet::new()
        }
    }
}

/// Persist the user-stop set atomically (temp file + rename). A write failure
/// is logged, never fatal — the in-memory set still governs this session.
fn save_user_stopped(state_dir: &Path, set: &HashSet<String>) {
    #[derive(Serialize)]
    struct State<'a> {
        user_stopped: Vec<&'a str>,
    }
    let mut names: Vec<&str> = set.iter().map(|s| s.as_str()).collect();
    names.sort();
    let body = match serde_json::to_string_pretty(&State {
        user_stopped: names,
    }) {
        Ok(b) => b,
        Err(e) => {
            warn!("cannot serialize the user-stopped set: {e}");
            return;
        }
    };
    let path = state_dir.join(USER_STOPPED_FILE);
    let tmp = state_dir.join(format!("{USER_STOPPED_FILE}.tmp"));
    if let Err(e) = std::fs::write(&tmp, body) {
        warn!("cannot write {}: {e}", tmp.display());
        return;
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        warn!("cannot replace {}: {e}", path.display());
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Record a successful spawn in [`SupervisorState::start_order`], deduplicated
/// (a restart of an already recorded program keeps its original position).
/// Both hosts record; only `Host::Dev` stops in reverse of this order.
fn record_start_order(st: &mut SupervisorState, name: &str) {
    if !st.start_order.iter().any(|n| n == name) {
        st.start_order.push(name.to_string());
    }
}

/// What the one-time record migration decided (harden-daemon-autostart 2.4).
#[derive(Debug, PartialEq, Eq)]
enum RecordMigration {
    /// The legacy record was copied to the state dir and the old file removed.
    Migrated,
    /// The state dir already has a record — the legacy file MUST NOT be
    /// overwritten, so it is left in place (and ignored).
    TargetAlreadyPresent,
    /// Nothing to migrate (no legacy file, or the copy failed — the old file
    /// stays so a later start can retry).
    NothingToMigrate,
}

/// One-time migration of the user-stop record out of the legacy location
/// (`<log_dir>/state.json`) into the effective state dir, so changing or
/// clearing `log_dir` can never lose it. Rules: an existing record at the
/// target MUST NOT be overwritten, and every failure only warns.
fn migrate_user_stopped_record(old_dir: &Path, state_dir: &Path) -> RecordMigration {
    let old = old_dir.join(USER_STOPPED_FILE);
    let new = state_dir.join(USER_STOPPED_FILE);
    if new.exists() {
        return RecordMigration::TargetAlreadyPresent;
    }
    let text = match std::fs::read_to_string(&old) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return RecordMigration::NothingToMigrate;
        }
        Err(e) => {
            warn!("cannot read the legacy record {}: {e}", old.display());
            return RecordMigration::NothingToMigrate;
        }
    };
    // Atomic copy (temp file + rename) so a crash never leaves a half
    // written record at the target.
    let tmp = state_dir.join(format!("{USER_STOPPED_FILE}.migrate.tmp"));
    if let Err(e) = std::fs::write(&tmp, &text) {
        warn!(
            "cannot stage the record migration at {}: {e}",
            tmp.display()
        );
        return RecordMigration::NothingToMigrate;
    }
    if let Err(e) = std::fs::rename(&tmp, &new) {
        warn!(
            "cannot move the record migration into place at {}: {e}",
            new.display()
        );
        let _ = std::fs::remove_file(&tmp);
        return RecordMigration::NothingToMigrate;
    }
    if let Err(e) = std::fs::remove_file(&old) {
        warn!(
            "migrated the user-stop record to {} but cannot remove {}: {e}",
            new.display(),
            old.display()
        );
    } else {
        log::info!(
            "migrated the user-stop record {} -> {}",
            old.display(),
            new.display()
        );
    }
    RecordMigration::Migrated
}

/// Create `dir` and prove it is writable (a throwaway probe file). The error
/// text feeds the caller's fallback warning.
fn ensure_dir_writable(dir: &Path) -> std::result::Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create it: {e}"))?;
    let probe = dir.join(format!(".ak-state-probe-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| format!("cannot write into it: {e}"))?;
    std::fs::remove_file(&probe).map_err(|e| format!("cannot clean the probe: {e}"))?;
    Ok(())
}

/// Windows service run mode (`daemon start --service <name>`): the SCM entry
/// latches its service name before the dispatcher starts, and the Windows
/// state-dir default keys off it (%ProgramData% vs %LOCALAPPDATA%).
fn windows_service_mode() -> bool {
    #[cfg(windows)]
    {
        crate::service::windows_service_mode()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// One program's entry in the pending-change projection: the on-disk config
/// differs from what the daemon is currently running (or the program is not
/// yet known to the daemon at all).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingProgram {
    pub app: String,
    pub program: String,
    /// Running now (`true`) vs not running (`false`): a changed program that
    /// is up will restart on apply; a stopped one only gets redefined.
    pub running: bool,
}

/// The detected-but-not-yet-applied configuration diff, as shown by
/// `GET /v1/pending`, the `reload` preview and the WS snapshot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PendingDoc {
    pub programs: Vec<PendingProgram>,
    pub apps_added: Vec<String>,
    pub apps_removed: Vec<String>,
    /// Daemon fields that cannot hot-apply (host/port/auth...).
    pub daemon_hints: Vec<String>,
    /// Per-app load failures isolated by detection (bad files keep the old
    /// definition; the text explains what is wrong).
    pub errors: Vec<String>,
}

impl PendingDoc {
    pub fn is_empty(&self) -> bool {
        self.programs.is_empty()
            && self.apps_added.is_empty()
            && self.apps_removed.is_empty()
            && self.daemon_hints.is_empty()
            && self.errors.is_empty()
    }
}

/// What an apply did to one program (one entry per in-scope program).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgramAction {
    pub app: String,
    pub program: String,
    /// Disk config differs from the running definition (new = changed).
    pub changed: bool,
    /// update-and-restart | update-only | restart | start | keep-stopped |
    /// none | remove
    pub action: String,
    /// "ok" or a short failure explanation.
    pub result: String,
}

/// The structured result of one `apply`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ApplyResult {
    pub programs: Vec<ProgramAction>,
    pub apps_added: Vec<String>,
    pub apps_removed: Vec<String>,
    pub daemon_hints: Vec<String>,
    /// Apps whose (re)load failed during this apply; their pending entry is
    /// kept so a later apply can retry.
    pub errors: Vec<String>,
    /// One human-readable line ("no changes" when nothing was pending).
    pub summary: String,
}

/// A full detection pass: what differs between disk and the running
/// daemon, without touching any process.
struct Detection {
    config: DaemonConfig,
    /// Apps that loaded cleanly (their definitions may still differ from
    /// what is running — that is what `pending` is about).
    resolved: Vec<ResolvedApp>,
    records: Vec<AppRecord>,
    /// Apps whose files failed to load; they keep their old definition.
    failed: Vec<String>,
}

// -- host profiles (add-dev-webui D1) ---------------------------------------

/// Which runtime host drives a [`Supervisor`]. The host is **data**, not a
/// trait object (design D1): every difference between the daemon and `ak dev`
/// is a policy lookup on this value, so the state machine, command queue and
/// action path stay a single implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// The long-running daemon: registry-backed, disk-persisted, perpetual.
    Daemon,
    /// `ak dev`: in-process, memory-only, ends when the programs do.
    /// Constructed by the dev entry point (`main::dev_cmd`).
    Dev,
}

/// The one policy table per host (design D1). Each axis is a named enum so a
/// decision point reads as a policy lookup rather than a boolean guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostPolicy {
    pub pull_up: PullUp,
    pub deps_ready: DepsReady,
    pub persistence: Persistence,
    pub registry: RegistryWatch,
    pub lifetime: Lifetime,
    pub stop_order: StopOrder,
    pub poll_interval: PollInterval,
    /// Effective `log.file` when the declaration leaves it unset: the
    /// daemon writes log files by default, `ak dev` keeps memory/terminal
    /// only unless `file = true` is declared.
    pub default_log_file: bool,
}

/// Whether startup honors each program's `restart` policy. `Always` starts
/// everything once (`restart = "no"` only means "do not restart after exit").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullUp {
    HonorRestartPolicy,
    Always,
}

/// What counts as a ready dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepsReady {
    /// The daemon gate: `running` is enough.
    Running,
    /// `ak dev`: `running` **and** health confirmed (when a check exists).
    RunningAndHealthy,
}

/// Whether construction may create directories and read/write `state.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    Disk,
    Memory,
}

/// Whether the loop periodically rescans the registry for disk edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryWatch {
    Scan,
    None,
}

/// When the supervision loop returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    Perpetual,
    UntilAllTerminal,
}

/// Order of stopping the remaining programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOrder {
    PriorityReverse,
    StartOrderReverse,
}

/// Tick cadence: the configured `monitor_interval` or a fixed short period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollInterval {
    Configured,
    Fixed(Duration),
}

/// `ak dev` tick cadence: the historical foreground feel (design D3).
pub const DEV_POLL_INTERVAL: Duration = Duration::from_millis(50);

impl Host {
    /// The whole policy table for this host. Pure: no I/O, no caching.
    pub fn policy(self) -> HostPolicy {
        match self {
            Host::Daemon => HostPolicy {
                pull_up: PullUp::HonorRestartPolicy,
                deps_ready: DepsReady::Running,
                persistence: Persistence::Disk,
                registry: RegistryWatch::Scan,
                lifetime: Lifetime::Perpetual,
                stop_order: StopOrder::PriorityReverse,
                poll_interval: PollInterval::Configured,
                default_log_file: true,
            },
            Host::Dev => HostPolicy {
                pull_up: PullUp::Always,
                deps_ready: DepsReady::RunningAndHealthy,
                persistence: Persistence::Memory,
                registry: RegistryWatch::None,
                lifetime: Lifetime::UntilAllTerminal,
                stop_order: StopOrder::StartOrderReverse,
                poll_interval: PollInterval::Fixed(DEV_POLL_INTERVAL),
                default_log_file: false,
            },
        }
    }

    /// The console's self-description (`GET /api/mode`).
    pub fn console_mode(self) -> &'static str {
        match self {
            Host::Daemon => "daemon",
            Host::Dev => "dev",
        }
    }
}

/// Why [`Supervisor::run`] returned. The host gives it meaning: the daemon
/// ignores it, `ak dev` maps it to its exit code and terminal lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// A shutdown was requested (signal, `Command::Shutdown`, reload…).
    Shutdown,
    /// Every program reached a terminal state on its own (dev lifetime only).
    AllTerminal,
    /// A program became `fatal` (dev lifetime only; the rest were stopped).
    Fatal,
}

/// Everything the API threads read and the main loop mutates.
pub struct SupervisorState {
    pub programs: HashMap<String, ManagedProgram>,
    pub apps: Vec<AppRecord>,
    pub config: DaemonConfig,
    pub config_dir: PathBuf,
    pub shutdown: AtomicBool,
    /// Latest detection outcome (disk config vs running definitions).
    /// Written by the supervision loop, read by the API threads.
    pub pending: PendingDoc,
    /// mtime+size snapshot per config file, to skip re-parsing unchanged
    /// files on every detect pass.
    pub file_stamps: HashMap<PathBuf, (std::time::SystemTime, u64)>,
    /// Programs the user explicitly stopped (persisted across daemon restarts
    /// in `{state_dir}/state.json`). Consulted by `unless-stopped` to decide
    /// whether to pull a program up at daemon start / on apply. `always` and
    /// `on-failure` ignore it; shutdown never writes it.
    pub user_stopped: HashSet<String>,
    /// The effective persistent-state directory (harden-daemon-autostart):
    /// resolved at startup (explicit `state_dir` → `$STATE_DIRECTORY` →
    /// platform State default) and pinned for this session, deliberately
    /// independent of `log_dir`. Falls back to the effective `log_dir` when
    /// nothing is derivable or the directory is unusable.
    pub state_dir: PathBuf,
    /// The service manager running this daemon, judged once at startup
    /// (harden-daemon-autostart 4.3): `Some("systemd")` / `Some("scm")` when
    /// service-managed, `None` for manual starts. The status projection
    /// (`managed_by`) and the shutdown 409 gate both read it.
    pub managed_by: Option<&'static str>,
    /// run-daemon-first D1: ad-hoc apps that are started but not yet persisted
    /// (keyed by app name). Detection merges these so their programs survive
    /// periodic rescans until the commit lands or the abort drops them.
    pub staged: HashMap<String, StagedApp>,
    /// Names of programs whose spawn succeeded, in first-spawn order
    /// (add-dev-webui D3). Recorded for both hosts; only `Host::Dev` stops in
    /// reverse of it. Re-spawns of an already recorded name do not duplicate.
    pub start_order: Vec<String>,
}

pub struct Supervisor {
    pub state: Arc<Mutex<SupervisorState>>,
    queue: Mutex<VecDeque<Command>>,
    cv: Condvar,
    pub health_tasks: health::TaskMap,
    /// Latest metrics from the sideband sampler thread; the only writer is
    /// [`crate::metrics::spawn_sampler`], the supervision loop never touches it.
    pub metrics: Arc<crate::metrics::MetricsTable>,
    /// (program, action) mutual exclusion for custom actions. Only the
    /// control-plane worker threads touch it — never the supervision loop.
    pub actions: Arc<crate::action::ActionRuns>,
    /// Web-console intent handle (config-driven-webui): reload publishes a
    /// new intent here, the resident manager thread converges the runtime.
    pub webui: Arc<WebuiControl>,
    /// The console's access-control state (`webui.auth_token`), published by
    /// whichever console instance is currently bound so the credential
    /// endpoints answer consistently with the guard middleware.
    pub console_auth: Mutex<std::sync::Arc<crate::web::ConsoleAuth>>,
    config_path: Mutex<PathBuf>,
    started: std::time::Instant,
    interval: Duration,
    /// Which host drives this instance (add-dev-webui D1). Policy decisions
    /// are `self.host.policy()` lookups; the value itself is immutable.
    host: Host,
}

impl Supervisor {
    /// The daemon constructor (`= new_for(Host::Daemon, …)`): signature and
    /// behavior unchanged so every existing test and call site keeps working.
    pub fn new(config: DaemonConfig, config_dir: &Path) -> Result<Arc<Self>> {
        Self::new_for(Host::Daemon, config, config_dir)
    }

    /// Host-selectable constructor (add-dev-webui D2). Only `Persistence::Disk`
    /// touches the filesystem: directory creation, record migration and the
    /// `state.json` read all live behind that policy branch. `Memory` leaves
    /// `state_dir` empty and loads an empty user-stopped set.
    pub fn new_for(host: Host, config: DaemonConfig, config_dir: &Path) -> Result<Arc<Self>> {
        let policy = host.policy();
        let log_dir = config::resolve_path(&config.daemon.log_dir, config_dir);
        let state_dir = match policy.persistence {
            Persistence::Disk => {
                std::fs::create_dir_all(&log_dir)
                    .with_context(|| format!("failed to create log dir: {}", log_dir.display()))?;
                // Effective persistent-state dir (harden-daemon-autostart 2.3):
                // explicit `state_dir` → $STATE_DIRECTORY → platform State
                // default, pinned for this session and independent of log_dir.
                // Nothing derivable, an uncreatable or an unwritable directory
                // only warns and falls back to log_dir — it must not block
                // startup.
                match config::resolve_state_dir(&config::StateDirEnv::capture(
                    config.daemon.state_dir.as_deref(),
                    windows_service_mode(),
                )) {
                    Some(dir) => {
                        let dir = config::resolve_path(&dir, config_dir);
                        match ensure_dir_writable(&dir) {
                            Ok(()) => {
                                // One-time migration from the legacy log_dir
                                // record; same dir (or an existing target) is
                                // a no-op.
                                migrate_user_stopped_record(&log_dir, &dir);
                                dir
                            }
                            Err(e) => {
                                warn!(
                                    "state dir {} unusable ({}); falling back to log_dir {} for the \
                                     persistent state",
                                    dir.display(),
                                    e,
                                    log_dir.display()
                                );
                                log_dir.clone()
                            }
                        }
                    }
                    None => {
                        warn!(
                            "cannot derive a persistent state dir; falling back to log_dir {} for \
                             the persistent state",
                            log_dir.display()
                        );
                        log_dir.clone()
                    }
                }
            }
            // `ak dev` writes nothing: no log_dir, no state_dir, no state.json.
            Persistence::Memory => PathBuf::new(),
        };
        let interval = match policy.poll_interval {
            PollInterval::Configured => {
                Duration::from_secs_f64(config.daemon.monitor_interval.max(0.05))
            }
            PollInterval::Fixed(period) => period,
        };
        // Load the persisted "user stopped" records (unless-stopped support)
        // from the effective state dir: a missing file is an empty set, a
        // corrupt one is warned about and treated as empty (worst case: one
        // extra pull-up). A memory-only host starts empty.
        let user_stopped = match policy.persistence {
            Persistence::Disk => load_user_stopped(&state_dir),
            Persistence::Memory => HashSet::new(),
        };
        Ok(Arc::new(Supervisor {
            state: Arc::new(Mutex::new(SupervisorState {
                programs: HashMap::new(),
                apps: Vec::new(),
                config,
                config_dir: config_dir.to_path_buf(),
                shutdown: AtomicBool::new(false),
                pending: PendingDoc::default(),
                file_stamps: HashMap::new(),
                user_stopped,
                state_dir,
                managed_by: None,
                staged: HashMap::new(),
                start_order: Vec::new(),
            })),
            queue: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
            health_tasks: Arc::new(Mutex::new(HashMap::new())),
            metrics: Arc::new(crate::metrics::MetricsTable::new()),
            actions: crate::action::ActionRuns::new(),
            webui: WebuiControl::new(),
            console_auth: Mutex::new(std::sync::Arc::new(crate::web::ConsoleAuth::disabled())),
            config_path: Mutex::new(config_dir.join("appkeeper.toml")),
            started: std::time::Instant::now(),
            interval,
            host,
        }))
    }

    /// The host this instance runs as (console capabilities, projections).
    pub fn host(&self) -> Host {
        self.host
    }

    /// Has a stop signal already requested shutdown? Repeated signals while
    /// the stop sequence is in flight must not forward again or shorten the
    /// wait.
    pub fn shutdown_requested(&self) -> bool {
        self.state
            .lock()
            .unwrap()
            .shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Forward a signal to every live program's process group (foreground
    /// terminal Ctrl+C / Ctrl+\ semantics, design D4). Non-blocking and
    /// best-effort: programs that already stopped are skipped.
    pub fn forward_signal_to_program_groups(&self, sig: crate::platform::Signal) {
        let pids: Vec<u32> = {
            let st = self.state.lock().unwrap();
            st.programs
                .values()
                .filter(|p| {
                    matches!(
                        p.state(),
                        ProgramState::Starting | ProgramState::Running | ProgramState::Stopping
                    )
                })
                .filter_map(|p| p.pid())
                .collect()
        };
        for pid in pids {
            if let Err(e) = crate::platform::send_group_signal(pid, sig) {
                log::debug!("forward {} to process group {pid} failed: {e}", sig.name());
            }
        }
    }

    /// Forward a terminal resize to every active pty-backed program.
    pub fn resize_ptys(&self, rows: u16, cols: u16) {
        let mut st = self.state.lock().unwrap();
        for p in st.programs.values_mut() {
            p.resize_pty(rows, cols);
        }
    }

    /// Snapshot the runtime values `${...}` substitution can resolve to (one
    /// state lock, then the worker thread substitutes + spawns without
    /// touching supervisor state). This is the one place that needs both the
    /// state and the host (add-dev-webui D7): `ak dev` has no control
    /// socket/log_dir/app_dir, while the daemon reports its configured paths.
    pub fn action_context(&self) -> crate::action::RunContext {
        let st = self.state.lock().unwrap();
        let mut ctx = match self.host {
            Host::Daemon => crate::action::RunContext {
                daemon_pid: std::process::id(),
                daemon_socket: st.config.daemon.socket.to_string_lossy().into_owned(),
                daemon_log_dir: config::resolve_path(&st.config.daemon.log_dir, &st.config_dir),
                daemon_app_dir: config::resolve_path(&st.config.daemon.app_dir, &st.config_dir),
                ..Default::default()
            },
            Host::Dev => crate::action::RunContext {
                // The dev process itself is the host; the other `daemon.*`
                // variables resolve to empty strings.
                daemon_pid: std::process::id(),
                ..Default::default()
            },
        };
        for a in &st.apps {
            ctx.apps.insert(a.name.clone(), a.path.clone());
        }
        for p in st.programs.values() {
            ctx.programs.insert(
                p.def.name.clone(),
                crate::action::ProgramVars {
                    pid: p.pid(),
                    state: p.state().to_string(),
                    app: p.def.app.clone().unwrap_or_default(),
                    work_dir: p.def.work_dir.clone(),
                    log_dir: p.log_dir.clone(),
                },
            );
        }
        ctx
    }

    /// Remember where the daemon config lives so `reload` re-reads it.
    pub fn set_config_path(&self, p: &Path) {
        *self.config_path.lock().unwrap() = p.to_path_buf();
    }

    /// harden-daemon-autostart 4.3: `run_daemon_core` judges the service
    /// manager once at startup (`service::managed_source`) and injects the
    /// result here, before the control endpoint is bound — the status
    /// projection and the shutdown gate can then only ever see a settled
    /// answer.
    pub fn set_managed_by(&self, source: Option<&'static str>) {
        self.state.lock().unwrap().managed_by = source;
    }

    /// Where the daemon config lives (config-source display for the console).
    pub fn config_path(&self) -> PathBuf {
        self.config_path.lock().unwrap().clone()
    }

    /// How long the daemon has been running (console overview).
    pub fn uptime_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn enqueue(&self, cmd: Command) {
        self.queue.lock().unwrap().push_back(cmd);
        self.cv.notify_all();
    }

    pub fn request_shutdown(&self) {
        self.state
            .lock()
            .unwrap()
            .shutdown
            .store(true, Ordering::SeqCst);
        self.cv.notify_all();
    }

    fn pop_command(&self) -> Option<Command> {
        self.queue.lock().unwrap().pop_front()
    }

    // -- bootstrap ----------------------------------------------------------

    /// Load every registered app and start eligible programs.
    pub fn bootstrap(&self) -> Result<()> {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let listed = registry::list(&config, &config_dir)?;
        let mut records = Vec::new();
        let mut resolved: Vec<ResolvedApp> = Vec::new();
        for l in &listed {
            // A record's position decides what it is (add-standalone-programs
            // D3): `adhoc/` records resolve as standalone programs (an older
            // `[app]` table is metadata/defaults only) and MUST NOT become an
            // app record; top-level records stay apps.
            let what = if l.standalone {
                "standalone record"
            } else {
                "app"
            };
            if let Some(reason) = &l.broken {
                error!(
                    "{what}[{}] failed to load at startup (skipped): {}",
                    l.name, reason
                );
                continue;
            }
            match registry::resolve_listed(&config, l) {
                Ok(a) => match config::check_identity_feasible(&a) {
                    Ok(warnings) => {
                        for w in warnings {
                            warn!("{w}");
                        }
                        if !a.standalone {
                            records.push(AppRecord {
                                name: a.name.clone(),
                                path: a.path.clone(),
                                desc: a.desc.clone(),
                                priority: a.priority,
                            });
                        }
                        resolved.push(a);
                    }
                    // A non-root daemon cannot switch users: isolate this app
                    // like any other broken record instead of spawning into a
                    // restart loop (process-management spec).
                    Err(e) => error!(
                        "{what}[{}] failed to load at startup (skipped): {e:#}",
                        l.name
                    ),
                },
                Err(e) => error!(
                    "{what}[{}] failed to load at startup (skipped): {e:#}",
                    l.name
                ),
            }
        }
        // Uniqueness of program names across apps is enforced at add-time, but
        // files may have drifted since; report instead of refusing to boot.
        if let Err(e) = config::validate_all(&resolved) {
            error!("cross-app validation problem at startup: {e}");
        }
        {
            let mut st = self.state.lock().unwrap();
            let log_dir = config::resolve_path(&st.config.daemon.log_dir, &st.config_dir);
            let daemon_buffer = st.config.daemon.log_buffer_bytes();
            for app in &resolved {
                for p in app.programs.clone() {
                    let budget = effective_log_buffer_bytes(&p, daemon_buffer);
                    st.programs.insert(
                        p.name.clone(),
                        ManagedProgram::new(p, log_dir.clone(), budget),
                    );
                }
            }
            st.apps = records;
        }
        self.sync_health_tasks();
        {
            let st = self.state.lock().unwrap();
            info!(
                "bootstrap: {} app(s), {} program(s)",
                st.apps.len(),
                st.programs.len()
            );
        }
        self.start_eligible();
        Ok(())
    }

    /// Install a resolved, in-memory declaration (add-dev-webui D2): one app
    /// record (its `path` is the declaration file) plus every program, with
    /// the effective `log.file` deciding the sink and the host deciding the
    /// spawn shape. A single-program dev run uses `DevSingle` (pty vs pipe is
    /// decided at spawn from `ak dev`'s stdio); a multi-program run uses
    /// `DevPrefixed`. Never scans `app_dir`, never writes `file_stamps`,
    /// never produces pending. The caller (the dev entry point) renders TOML.
    pub fn bootstrap_resolved(&self, app: ResolvedApp) -> Result<()> {
        let policy = self.host.policy();
        // `log_dir` differs by host: the daemon keeps its configured
        // `daemon.log_dir`; dev writes beside the declaration under
        // `{declaration dir}/.appkeeper/logs/` and only creates it lazily
        // when the program's effective `log.file` is true. The global buffer
        // fallback differs too: daemon -> configured `log_buffer_size`, dev
        // -> the built-in 2MB (a dev run never reads the daemon key).
        let dev_log_dir = app
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
            .join(".appkeeper")
            .join("logs");
        let (log_dir, default_buffer) = {
            let st = self.state.lock().unwrap();
            let log_dir = match self.host {
                Host::Daemon => config::resolve_path(&st.config.daemon.log_dir, &st.config_dir),
                Host::Dev => dev_log_dir,
            };
            let default_buffer = match self.host {
                Host::Daemon => st.config.daemon.log_buffer_bytes(),
                Host::Dev => config::DEFAULT_LOG_BUFFER_BYTES,
            };
            (log_dir, default_buffer)
        };
        let ResolvedApp {
            name,
            path,
            desc,
            priority,
            standalone,
            programs,
        } = app;
        // Attachment shape (design D2): daemon keeps its pipe shape; dev has
        // one single-program shape (`DevSingle`: pty when `ak dev`'s
        // stdin+stdout are terminals, pipe otherwise) and one prefixed
        // multi-program shape. `--no-webui` never changes the shape.
        let mode = match self.host {
            Host::Daemon => crate::program::SpawnMode::Daemon,
            Host::Dev => {
                if programs.len() == 1 {
                    crate::program::SpawnMode::DevSingle
                } else {
                    crate::program::SpawnMode::DevPrefixed
                }
            }
        };
        {
            let mut st = self.state.lock().unwrap();
            for def in programs {
                let program_name = def.name.clone();
                let budget = effective_log_buffer_bytes(&def, default_buffer);
                let log_file = def.log_file.unwrap_or(policy.default_log_file);
                let program = ManagedProgram::new(def, log_dir.clone(), budget)
                    .with_spawn_mode(mode)
                    .with_log_file(log_file);
                st.programs.insert(program_name, program);
            }
            if !standalone {
                st.apps.push(AppRecord {
                    name,
                    path: path.clone(),
                    desc,
                    priority,
                });
            }
        }
        // The console's `config_source` is the declaration file for `ak dev`.
        if self.host == Host::Dev {
            self.set_config_path(&path);
        }
        self.sync_health_tasks();
        {
            let st = self.state.lock().unwrap();
            info!(
                "bootstrap_resolved: {} app(s), {} program(s)",
                st.apps.len(),
                st.programs.len()
            );
        }
        self.start_eligible();
        Ok(())
    }

    fn sync_health_tasks(&self) {
        let st = self.state.lock().unwrap();
        let mut tasks = self.health_tasks.lock().unwrap();
        tasks.clear();
        for p in st.programs.values() {
            if let Some(h) = &p.def.health {
                tasks.insert(p.def.name.clone(), health::HealthTask { check: h.clone() });
            }
        }
    }

    // -- ordered startup ----------------------------------------------------

    /// Priority-ordered startup with dependency waiting/giving-up. Programs
    /// whose dependencies are not yet running stay `stopped` (with a wait
    /// reason); permanently unavailable dependencies make them `fatal`.
    ///
    /// Pull-up eligibility and dependency readiness are host policy
    /// (add-dev-webui D3): the daemon honors each program's `restart` policy
    /// and needs only `running` dependencies; `ak dev` starts every declared
    /// program once (`restart = "no"` only means "do not restart after exit")
    /// and waits for health-confirmed dependencies.
    pub fn start_eligible(&self) {
        let policy = self.host.policy();
        enum Action {
            Spawn,
            Fatalize(String),
        }
        loop {
            let snapshot: Vec<(String, Vec<String>)> = {
                let st = self.state.lock().unwrap();
                let mut eligible: Vec<&AppRecord> = st.apps.iter().collect();
                eligible.sort_by_key(|a| (a.priority, a.name.clone()));
                let mut names: Vec<String> = eligible
                    .iter()
                    .flat_map(|a| {
                        let mut names: Vec<&String> = st
                            .programs
                            .values()
                            .filter(|p| p.def.owner() == Some(a.name.as_str()))
                            .map(|p| &p.def.name)
                            .collect();
                        names.sort();
                        names.into_iter().cloned().collect::<Vec<_>>()
                    })
                    .collect();
                // Standalone programs have no app record to order them; they
                // start after the apps, by name (add-standalone-programs 1.3).
                let mut standalone: Vec<String> = st
                    .programs
                    .values()
                    .filter(|p| p.def.is_standalone())
                    .map(|p| p.def.name.clone())
                    .collect();
                standalone.sort();
                names.extend(standalone);
                names
                    .into_iter()
                    .map(|n| {
                        let deps = st
                            .programs
                            .get(&n)
                            .map(|p| p.def.depends_on.clone())
                            .unwrap_or_default();
                        (n, deps)
                    })
                    .collect()
            };
            // Pass 1: decide (immutable).
            let mut actions: Vec<(String, Action)> = Vec::new();
            {
                let st = self.state.lock().unwrap();
                for (name, deps) in &snapshot {
                    let Some(p) = st.programs.get(name) else {
                        continue;
                    };
                    if p.state() != ProgramState::Stopped || p.user_stopped() {
                        continue;
                    }
                    // `no` programs are never pulled up; `unless-stopped`
                    // honors the persisted "user stopped" record. `ak dev`
                    // starts everything once, `restart = "no"` notwithstanding.
                    let pulls_up = match policy.pull_up {
                        PullUp::HonorRestartPolicy => {
                            p.def.restart.pulls_up(st.user_stopped.contains(name))
                        }
                        PullUp::Always => true,
                    };
                    if !pulls_up {
                        continue;
                    }
                    let mut ready = true;
                    let mut dead = Vec::new();
                    for d in deps {
                        match st.programs.get(d) {
                            Some(dep) => match dep.state() {
                                ProgramState::Running => {
                                    // `ak dev` also requires the dependency's
                                    // health to be confirmed (when it has a
                                    // check).
                                    if policy.deps_ready == DepsReady::RunningAndHealthy
                                        && !dep.health_confirmed()
                                    {
                                        ready = false;
                                    }
                                }
                                ProgramState::Fatal => dead.push(format!(
                                    "{d} (fatal: {})",
                                    dep.fatal_reason().unwrap_or("unknown")
                                )),
                                ProgramState::Exited => dead.push(d.clone()),
                                _ => ready = false,
                            },
                            None => dead.push(format!("{d} (not registered)")),
                        }
                    }
                    if !dead.is_empty() {
                        actions.push((name.clone(), Action::Fatalize(dead.join(", "))));
                    } else if ready {
                        actions.push((name.clone(), Action::Spawn));
                    }
                }
            }
            // Pass 2: apply (mutable).
            let mut progress = false;
            {
                let mut st = self.state.lock().unwrap();
                let mut spawned_names: Vec<String> = Vec::new();
                for (name, action) in actions {
                    match action {
                        Action::Spawn => {
                            if let Some(p) = st.programs.get_mut(&name)
                                && p.state() == ProgramState::Stopped
                            {
                                p.spawn();
                                if p.pid().is_some() {
                                    spawned_names.push(name.clone());
                                }
                                progress = true;
                            }
                        }
                        Action::Fatalize(reason) => {
                            if let Some(p) = st.programs.get_mut(&name) {
                                p.mark_dependency_fatal(reason);
                            }
                        }
                    }
                }
                for name in spawned_names {
                    record_start_order(&mut st, &name);
                }
            }
            if !progress {
                break;
            }
        }
    }

    // -- command execution --------------------------------------------------

    fn execute(&self, cmd: Command) {
        match cmd {
            Command::Start { name, reply } => answer(reply, self.cmd_start(&name)),
            Command::Stop { name, reply } => answer(reply, self.cmd_stop(&name)),
            Command::Restart { name, reply } => {
                let r = self.cmd_stop(&name).and_then(|_| self.cmd_start(&name));
                answer(reply, r);
            }
            Command::AppFanout { kind, app, reply } => {
                answer(reply, self.cmd_app_fanout(kind, &app))
            }
            Command::HealthRestart { name } => {
                warn!("health checker requesting restart of program[{name}]");
                let _ = self.cmd_stop(&name);
                let _ = self.cmd_start(&name);
            }
            Command::AdhocUp { spec, reply } => {
                let _ = reply.send(self.cmd_adhoc_up(&spec));
            }
            Command::AdhocCommit { name, reply } => {
                let _ = reply.send(self.cmd_adhoc_commit(&name));
            }
            Command::AdhocAbort { name, reply } => {
                let _ = reply.send(self.cmd_adhoc_abort(&name));
            }
            Command::ComposeUp { req, reply } => {
                let _ = reply.send(self.cmd_compose_up(&req));
            }
            Command::Reload { reply } => answer(reply, self.cmd_reload()),
            Command::Remove {
                name,
                standalone,
                reply,
            } => {
                let _ = reply.send(self.cmd_remove(&name, standalone));
            }
            Command::Apply {
                scope,
                restart,
                reply,
            } => answer(reply, self.cmd_apply(&scope, restart)),
            Command::Shutdown { reply, flushed } => {
                answer(reply, Ok("shutting down".to_string()));
                // Wait (bounded) for the HTTP layer to write the response
                // before shutting down; without this the client races the
                // process exit and sees "Unexpected EOF" (exit 3).
                if let Some(rx) = flushed {
                    let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
                }
                self.request_shutdown();
            }
        }
    }

    fn cmd_start(&self, name: &str) -> Result<String> {
        let mut st = self.state.lock().unwrap();
        let (state_now, live) = {
            let p = st
                .programs
                .get_mut(name)
                .ok_or_else(|| anyhow::anyhow!("unknown program {name:?}"))?;
            if matches!(p.state(), ProgramState::Running | ProgramState::Starting) {
                bail!("program {name:?} is already {}", p.state());
            }
            p.clear_fatal();
            p.spawn();
            (p.state(), p.pid().is_some())
        };
        if live {
            record_start_order(&mut st, name);
        }
        // An explicit start clears the persisted "user stopped" record
        // (process-management spec: 对该程序的显式启动 SHALL 清除记录).
        let changed = st.user_stopped.remove(name);
        if changed && self.host.policy().persistence == Persistence::Disk {
            save_user_stopped(&st.state_dir, &st.user_stopped);
        }
        Ok(format!("program {name} is {state_now}"))
    }

    fn cmd_stop(&self, name: &str) -> Result<String> {
        let mut st = self.state.lock().unwrap();
        let already = {
            let p = st
                .programs
                .get_mut(name)
                .ok_or_else(|| anyhow::anyhow!("unknown program {name:?}"))?;
            if matches!(
                p.state(),
                ProgramState::Stopped | ProgramState::Exited | ProgramState::Fatal
            ) {
                Some(p.state())
            } else {
                p.stop();
                None
            }
        };
        if let Some(s) = already {
            return Ok(format!("program {name} was already {s}"));
        }
        // An explicit stop writes the persisted "user stopped" record, which
        // `unless-stopped` consults at daemon start / apply (process-management
        // spec). `always` ignores it; shutdown never writes it. The record
        // goes to the effective state dir, not log_dir. A memory-only host
        // keeps the in-memory flag but writes nothing.
        if st.user_stopped.insert(name.to_string())
            && self.host.policy().persistence == Persistence::Disk
        {
            save_user_stopped(&st.state_dir, &st.user_stopped);
        }
        Ok(format!("program {name} is stopped"))
    }

    // -- app-level fan-out --------------------------------------------------

    /// Programs of one app in fan-out order: dependency topological order
    /// among the app's programs with a name tie-break — the same effective
    /// ordering the daemon startup path uses (app priority is uniform within
    /// one app, names sort). Cross-app dependencies do not constrain the
    /// order. Stop is the reverse of this (actions spec: 排序复用
    /// process-management 规则).
    fn app_program_order(
        st: &SupervisorState,
        app: &str,
    ) -> std::result::Result<Vec<String>, String> {
        if !st.apps.iter().any(|a| a.name == app) {
            return Err(format!("unknown app {app:?}"));
        }
        let mut names: Vec<String> = st
            .programs
            .values()
            .filter(|p| p.def.owner() == Some(app))
            .map(|p| p.def.name.clone())
            .collect();
        if names.is_empty() {
            return Err(format!("app {app:?} has no programs"));
        }
        names.sort();
        let members: HashSet<&str> = names.iter().map(|s| s.as_str()).collect();
        // Dependency edges restricted to the app (deduplicated so a repeated
        // entry in depends_on cannot skew the in-degree).
        let mut edges: HashSet<(&str, &str)> = HashSet::new();
        for n in &names {
            let deps = st
                .programs
                .get(n.as_str())
                .map(|p| p.def.depends_on.as_slice())
                .unwrap_or(&[]);
            for d in deps {
                if members.contains(d.as_str()) {
                    edges.insert((d.as_str(), n.as_str()));
                }
            }
        }
        let mut indegree: HashMap<&str, usize> = names.iter().map(|n| (n.as_str(), 0)).collect();
        let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
        for (dep, dependent) in &edges {
            *indegree.entry(dependent).or_insert(0) += 1;
            dependents.entry(dep).or_default().push(dependent);
        }
        // Kahn's algorithm; the sorted frontier is the name tie-break.
        let mut ready: std::collections::BTreeSet<&str> = names
            .iter()
            .map(|n| n.as_str())
            .filter(|n| indegree[n] == 0)
            .collect();
        let mut out = Vec::with_capacity(names.len());
        while let Some(n) = ready.pop_first() {
            for dep in dependents.remove(n).unwrap_or_default() {
                let e = indegree.get_mut(dep).unwrap();
                *e -= 1;
                if *e == 0 {
                    ready.insert(dep);
                }
            }
            out.push(n.to_string());
        }
        if out.len() < names.len() {
            // Unreachable: validate_all rejects dependency cycles at load.
            // Keep the fan-out total anyway instead of silently dropping.
            let done: HashSet<String> = out.iter().cloned().collect();
            for n in &names {
                if !done.contains(n) {
                    out.push(n.clone());
                }
            }
        }
        Ok(out)
    }

    /// Expand one app fan-out: sequential per-program runs of the existing
    /// start/stop/restart logic (spawn clears `user_stopped`; stop is the
    /// reverse of the start order). Errors are recorded per program — the
    /// fan-out never aborts halfway.
    fn cmd_app_fanout(&self, kind: FanoutKind, app: &str) -> Result<String> {
        let order = {
            let st = self.state.lock().unwrap();
            Self::app_program_order(&st, app).map_err(|e| anyhow::anyhow!("{e}"))?
        };
        let seq: Vec<String> = match kind {
            FanoutKind::Start | FanoutKind::Restart => order,
            FanoutKind::Stop => order.into_iter().rev().collect(),
        };
        let mut steps = Vec::with_capacity(seq.len());
        for name in &seq {
            let result = match kind {
                FanoutKind::Start => {
                    let busy = {
                        let st = self.state.lock().unwrap();
                        st.programs
                            .get(name)
                            .map(|p| {
                                matches!(p.state(), ProgramState::Running | ProgramState::Starting)
                            })
                            .unwrap_or(true)
                    };
                    if busy {
                        Ok(format!("program {name} is already running"))
                    } else {
                        self.cmd_start(name)
                    }
                }
                FanoutKind::Stop => self.cmd_stop(name),
                // Restart bounces each program in start order: dependencies
                // come up first, every program is replaced in place.
                FanoutKind::Restart => self.cmd_stop(name).and_then(|_| self.cmd_start(name)),
            };
            steps.push(FanoutStep {
                program: name.clone(),
                result: match result {
                    Ok(text) => text,
                    Err(e) => format!("error: {e:#}"),
                },
            });
        }
        let fr = FanoutResult {
            app: app.to_string(),
            action: kind.as_str().to_string(),
            programs: steps,
        };
        serde_json::to_string(&fr).context("failed to serialize fan-out result")
    }

    // -- app removal (guard-remove-until-stopped D1–D3) ----------------------

    /// The single online removal path. Runs entirely inside one command turn,
    /// so start/restart/apply cannot interleave between the liveness check and
    /// the registration deletion (design D1).
    ///
    /// Order: resolve members → liveness guard → delete the registration
    /// record → only then mutate runtime state. A deletion failure therefore
    /// leaves the app and its programs untouched (D3).
    fn cmd_remove(
        &self,
        name: &str,
        standalone: bool,
    ) -> std::result::Result<RemoveOutcome, RemoveError> {
        // Resolve the target and its members inside one lock. `standalone`
        // selects the naming space: a program record in `adhoc/` or an app at
        // the top level. The two never cross (D6).
        let (config, config_dir, members, blockers, record_present) = {
            let st = self.state.lock().unwrap();
            let listed = registry::list(&st.config, &st.config_dir).unwrap_or_default();
            let record = listed.iter().find(|r| r.name == name);
            let is_standalone_record = record.is_some_and(|r| r.standalone);
            if standalone {
                // Only a standalone record (or its transitional in-memory
                // program) may be removed through the program endpoint. An
                // app or an app-owned program is a 400 — never delete it.
                if !is_standalone_record
                    && !st.programs.get(name).is_some_and(|p| p.def.is_standalone())
                {
                    return Err(
                        if record.is_some()
                            || st.apps.iter().any(|a| a.name == name)
                            || st.programs.contains_key(name)
                        {
                            RemoveError::NotStandalone(name.to_string())
                        } else {
                            RemoveError::UnknownProgram(name.to_string())
                        },
                    );
                }
            } else {
                // The app namespace excludes standalone records: `/v1/apps/
                // <name>/remove` for a standalone name is a 404 (D6).
                let known_app =
                    st.apps.iter().any(|a| a.name == name) || record.is_some_and(|r| !r.standalone);
                if !known_app {
                    return Err(RemoveError::UnknownApp(name.to_string()));
                }
            }
            let mut members: Vec<String> = st
                .programs
                .values()
                .filter(|p| {
                    if standalone {
                        p.def.is_standalone() && p.def.name == name
                    } else {
                        p.def.owner() == Some(name)
                    }
                })
                .map(|p| p.def.name.clone())
                .collect();
            // A standalone record whose program is not loaded yet (fresh
            // registration, pending apply) still defines the record's program
            // name — the record name by construction.
            if standalone
                && let Some(l) = record.filter(|r| r.standalone && r.broken.is_none())
                && let Ok(r) = registry::resolve_listed(&st.config, l)
            {
                members.extend(r.programs.into_iter().map(|p| p.name));
            }
            members.sort();
            members.dedup();
            let mut blockers: Vec<(String, ProgramState)> = members
                .iter()
                .filter_map(|n| st.programs.get(n))
                .filter(|p| !p.state().removable())
                .map(|p| (p.def.name.clone(), p.state()))
                .collect();
            blockers.sort_by(|a, b| a.0.cmp(&b.0));
            (
                st.config.clone(),
                st.config_dir.clone(),
                members,
                blockers,
                // `list` normally surfaces every record (broken links
                // included); the direct existence probe is the fallback for a
                // record the listing could not read, so the removal still
                // deletes instead of claiming "already unregistered".
                record.is_some() || registry::is_registered(&st.config, &st.config_dir, name),
            )
        };
        if !blockers.is_empty() {
            return Err(RemoveError::Busy {
                app: name.to_string(),
                blockers,
            });
        }
        // Registration deletion first (D3): a failure must not clean up state.
        //
        // A record that is already gone is NOT a failure: the operator may
        // have deleted it by hand, and the runtime entry is still there (that
        // is why the request resolved at all). The removal goal — the record
        // gone from the runtime projection and no pending unregistration left
        // — is still reachable in this turn, so cleanup runs and the result
        // says the record was already absent.
        let (deleted_file, already_unregistered, kept_config, record_path) = if record_present {
            let removed = if standalone {
                registry::remove_standalone(&config, &config_dir, name)
            } else {
                registry::remove(&config, &config_dir, name)
            }
            .map_err(|e| RemoveError::Delete(format!("{e:#}")))?;
            let path = removed.path.clone();
            let kept = if removed.deleted_file {
                None
            } else {
                Some(removed.path.display().to_string())
            };
            (removed.deleted_file, false, kept, path)
        } else {
            let path = if standalone {
                registry::adhoc_link_path(&config, &config_dir, name)
            } else {
                registry::link_path(&config, &config_dir, name)
            };
            (false, true, None, path)
        };
        let mut dropped: Vec<String> = Vec::new();
        {
            let mut st = self.state.lock().unwrap();
            for member in &members {
                if st.programs.remove(member).is_some() {
                    dropped.push(member.clone());
                }
            }
            st.apps.retain(|a| a.name != name);
            // The target's user-stop records die with it; other records stay
            // untouched.
            let mut changed = false;
            for member in &members {
                changed |= st.user_stopped.remove(member);
            }
            if changed {
                save_user_stopped(&st.state_dir, &st.user_stopped);
            }
            // The removal itself must never surface as a pending item. For a
            // standalone record the pending entries are keyed by program name
            // (its app field is the record name), so match both.
            st.pending
                .programs
                .retain(|p| p.app != name && !members.contains(&p.program));
            st.pending.apps_added.retain(|a| a != name);
            st.pending.apps_removed.retain(|a| a != name);
        }
        self.sync_health_tasks();
        // Republish the pending projection against the post-removal disk.
        if let Err(e) = self.detect(true) {
            warn!("[{name}]: removal succeeded but the pending rescan failed: {e:#}");
        }
        Ok(RemoveOutcome {
            app: name.to_string(),
            standalone,
            config_path: record_path.display().to_string(),
            deleted_file,
            kept_config,
            already_unregistered,
            programs: dropped,
            applied: true,
        })
    }

    // -- reload / apply -----------------------------------------------------

    /// Lead-in for the pending error of a record whose file did not resolve.
    /// `kept old config` holds only while the previously loaded definition is
    /// still managed (apply-workflow spec: 隔离并保持旧定义); after a restart
    /// that skipped the broken file at bootstrap there is nothing to keep and
    /// the record is simply `not loaded`.
    fn kept_or_unloaded(st: &SupervisorState, l: &registry::ListedApp) -> &'static str {
        let loaded = if l.standalone {
            st.programs.contains_key(&l.name)
        } else {
            st.apps.iter().any(|a| a.name == l.name)
        };
        if loaded {
            "kept old config"
        } else {
            "not loaded"
        }
    }

    /// Rescan the registry and daemon config, compute the pending diff and
    /// publish it. `rescan` forces a full pass (reload/apply commands); the
    /// periodic tick passes `false` so unchanged files (mtime+size match)
    /// skip re-parsing. Errors mean the daemon config itself is invalid —
    /// the previously published pending state is then left untouched.
    fn detect(&self, rescan: bool) -> Result<PendingDoc> {
        let config_path = self.config_path.lock().unwrap().clone();
        let (new_config, _) = DaemonConfig::load_or_default(&config_path)
            .map_err(|e| anyhow::anyhow!("detection failed, daemon config invalid: {e:#}"))?;
        let config_dir = self.state.lock().unwrap().config_dir.clone();

        let listed = registry::list(&new_config, &config_dir)?;
        let stamps_now = self.state.lock().unwrap().file_stamps.clone();
        let cached_defs: Mutex<HashMap<PathBuf, ResolvedApp>> = Mutex::new(HashMap::new());
        let mut errors: Vec<String> = Vec::new();
        let mut new_records: Vec<AppRecord> = Vec::new();
        let mut resolved: Vec<ResolvedApp> = Vec::new();

        for l in &listed {
            // Position decides the record kind (add-standalone-programs 1.3):
            // an `adhoc/` record is a standalone program, never an app record.
            let what = if l.standalone {
                "standalone record"
            } else {
                "app"
            };
            if let Some(reason) = &l.broken {
                let st = self.state.lock().unwrap();
                errors.push(format!(
                    "{what}[{}] {}: {reason}",
                    l.name,
                    Self::kept_or_unloaded(&st, l)
                ));
                if !l.standalone
                    && let Some(old) = st.apps.iter().find(|a| a.name == l.name)
                {
                    new_records.push(old.clone());
                }
                continue;
            }
            // Fast path: file unchanged since the last detection — reuse
            // the disk-side definitions we parsed last time (NOT the running
            // ones: a changed file stays "changed" until applied).
            if !rescan
                && file_stamp(&l.path).map(|s| stamps_now.get(&l.path) == Some(&s)) == Some(true)
            {
                let cached = cached_defs.lock().unwrap().get(&l.path).cloned();
                if let Some(a) = cached {
                    if !a.standalone {
                        new_records.push(AppRecord {
                            name: a.name.clone(),
                            path: a.path.clone(),
                            desc: a.desc.clone(),
                            priority: a.priority,
                        });
                    }
                    resolved.push(a);
                    continue;
                }
                // No cached parse yet (first pass after boot): fall through
                // to a full parse below.
            }
            match registry::resolve_listed(&new_config, l) {
                Ok(a) => {
                    cached_defs
                        .lock()
                        .unwrap()
                        .insert(l.path.clone(), a.clone());
                    if !a.standalone {
                        new_records.push(AppRecord {
                            name: a.name.clone(),
                            path: a.path.clone(),
                            desc: a.desc.clone(),
                            priority: a.priority,
                        });
                    }
                    resolved.push(a);
                }
                Err(e) => {
                    let st = self.state.lock().unwrap();
                    errors.push(format!(
                        "{what}[{}] {}: {e:#}",
                        l.name,
                        Self::kept_or_unloaded(&st, l)
                    ));
                    if !l.standalone
                        && let Some(old) = st.apps.iter().find(|a| a.name == l.name)
                    {
                        new_records.push(old.clone());
                    }
                }
            }
        }
        if let Err(e) = config::validate_all(&resolved) {
            // Cross-app conflict: refuse to publish any pending state; the
            // running config stays authoritative until the conflict is fixed.
            bail!("detection failed, cross-app validation failed: {e}");
        }
        // run-daemon-first D1: merge staged (started-but-unpersisted) apps so
        // their programs are treated as known and are neither dropped by
        // `keep` nor shown as pending. They are visible in `programs` for the
        // HTTP thread's startup wait.
        self.merge_staged(&mut resolved, &mut new_records);

        let mut doc = PendingDoc {
            errors,
            ..PendingDoc::default()
        };
        {
            let st = self.state.lock().unwrap();
            // Apps no longer registered on disk. A record that the disk now
            // classifies as standalone is not a removed app: its programs stay
            // managed under the owner-less model (the apply resets the app
            // identity, it does not remove work).
            let keep: HashSet<String> = new_records.iter().map(|a| a.name.clone()).collect();
            let standalone_names: HashSet<&str> = resolved
                .iter()
                .filter(|a| a.standalone)
                .map(|a| a.name.as_str())
                .collect();
            for a in &st.apps {
                if !keep.contains(&a.name) && !standalone_names.contains(a.name.as_str()) {
                    doc.apps_removed.push(a.name.clone());
                }
            }
            // Per-app program diff: hash mismatch, new program, or dropped
            // program (file no longer defines it) — all count as changed.
            for app in &resolved {
                // A standalone record is a program, never an app: it must not
                // surface as a registration change (add-standalone-programs
                // D2/D7).
                if app.standalone {
                    continue;
                }
                // A staged app is started-but-unpersisted: it is deliberately
                // absent from `st.apps` and MUST NOT show up as "added"
                // (run-daemon-first D1).
                if !st.apps.iter().any(|a| a.name == app.name) && !st.staged.contains_key(&app.name)
                {
                    doc.apps_added.push(app.name.clone());
                }
                let new_names: HashSet<&str> =
                    app.programs.iter().map(|p| p.name.as_str()).collect();
                for def in &app.programs {
                    let changed = match st.programs.get(&def.name) {
                        Some(p) => p.def.hash != def.hash,
                        None => true,
                    };
                    if changed {
                        let running = st
                            .programs
                            .get(&def.name)
                            .map(|p| p.is_running())
                            .unwrap_or(false);
                        doc.programs.push(PendingProgram {
                            app: app.name.clone(),
                            program: def.name.clone(),
                            running,
                        });
                    }
                }
                for p in st.programs.values() {
                    if p.def.owner() == Some(app.name.as_str())
                        && !new_names.contains(p.def.name.as_str())
                    {
                        doc.programs.push(PendingProgram {
                            app: app.name.clone(),
                            program: p.def.name.clone(),
                            running: p.is_running(),
                        });
                    }
                }
            }
            // Daemon fields that cannot hot-apply: the control endpoint is
            // bound once at startup and the listening socket is not rebindable
            // mid-flight.
            if st.config.daemon.socket != new_config.daemon.socket {
                doc.daemon_hints
                    .push("daemon socket changed: restart appkeeper to apply".into());
            }
        }
        // Refresh file stamps (all files we parsed).
        let mut stamps = HashMap::new();
        for l in &listed {
            if let Some(s) = file_stamp(&l.path) {
                stamps.insert(l.path.clone(), s);
            }
        }
        {
            let mut st = self.state.lock().unwrap();
            // Metadata-only changes hot-apply (design D7): refresh the live
            // records for apps still on disk in the same critical section that
            // publishes the pending diff. A record that failed to resolve kept
            // its old `AppRecord`, so assigning it back is a no-op. Priority,
            // membership and program definitions still change only via apply.
            for rec in &new_records {
                if let Some(live) = st.apps.iter_mut().find(|a| a.name == rec.name) {
                    live.desc = rec.desc.clone();
                }
            }
            // Program-level `desc` is metadata too (unify-name-desc D4): a
            // hash-unchanged program whose `desc` changed is refreshed in
            // place — no pending, no restart, pid unchanged.
            for app in &resolved {
                for def in &app.programs {
                    if let Some(live) = st.programs.get_mut(&def.name)
                        && live.def.hash == def.hash
                    {
                        live.def.desc = def.desc.clone();
                    }
                }
            }
            st.file_stamps = stamps;
            st.pending = doc.clone();
        }
        Ok(doc)
    }

    /// run-daemon-first D1: fold the staged apps into a detection result so
    /// their programs are treated as known. Called with the freshly resolved
    /// disk set before the pending diff is computed — a staged app therefore
    /// does not appear in `apps_added`/`programs` and is not dropped by the
    /// `keep` set. Only apps that are NOT yet on disk are merged (a committed
    /// staged app is already covered by its record).
    fn merge_staged(&self, resolved: &mut Vec<ResolvedApp>, records: &mut Vec<AppRecord>) {
        let staged: Vec<StagedApp> = {
            let st = self.state.lock().unwrap();
            st.staged.values().cloned().collect()
        };
        for s in staged {
            if records.iter().any(|r| r.name == s.app) {
                continue; // already visible on disk (committed)
            }
            records.push(AppRecord {
                name: s.resolved.name.clone(),
                path: s.resolved.path.clone(),
                desc: s.resolved.desc.clone(),
                priority: s.resolved.priority,
            });
            resolved.push(s.resolved.clone());
        }
    }

    // -- ad-hoc registration (run-daemon-first D1/D3) ------------------------

    /// The name one `ak run` submission registers under (add-standalone-
    /// programs D4/D5).
    ///
    /// - explicit `--id`: validated as a program name and never renamed.
    ///   Without `--force` any occupancy is a 409 conflict; with `--force`
    ///   the name is returned as-is (the overwrite path decides whether an
    ///   `adhoc/` record may be rewritten).
    /// - no `--id`: the command's file stem is the base. Free → use it;
    ///   taken → `<base>-N` with N = highest existing `<base>-k` + 1 (no gap
    ///   filling); a staged candidate is returned unchanged so the caller
    ///   reports the residual instead of starting a second process.
    ///   `--force` targets the base exactly and never participates in the
    ///   suffix search (D5).
    fn resolve_adhoc_name(&self, spec: &AdhocSpec) -> std::result::Result<AdhocName, AdhocUpError> {
        let explicit = spec.name.as_deref();
        let base = match explicit {
            Some(n) => n.to_string(),
            None => spec
                .command
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "program".to_string()),
        };
        validate_standalone_name(&base).map_err(AdhocUpError::Validation)?;
        if explicit.is_some() || spec.force {
            return match self.candidate_status(&base) {
                Occupancy::Free | Occupancy::Staged => Ok(AdhocName {
                    name: base,
                    auto_named: false,
                }),
                Occupancy::Taken => {
                    if spec.force {
                        // `--force` only overwrites run products: a same-name
                        // top-level record is refused here with a targeted
                        // message, and a same-name program of another app is
                        // refused by validation when the config is rendered.
                        if self.top_level_record_exists(&base) {
                            return Err(AdhocUpError::Validation(
                                self.top_level_overwrite_message(&base),
                            ));
                        }
                        Ok(AdhocName {
                            name: base,
                            auto_named: false,
                        })
                    } else {
                        Err(AdhocUpError::Conflict(adhoc_conflict_message(&base)))
                    }
                }
            };
        }
        match self.candidate_status(&base) {
            Occupancy::Free | Occupancy::Staged => {
                return Ok(AdhocName {
                    name: base,
                    auto_named: false,
                });
            }
            Occupancy::Taken => {}
        }
        let mut n = self.max_suffix(&base) + 1;
        loop {
            let candidate = format!("{base}-{n}");
            match self.candidate_status(&candidate) {
                Occupancy::Free | Occupancy::Staged => {
                    return Ok(AdhocName {
                        name: candidate,
                        auto_named: true,
                    });
                }
                Occupancy::Taken => n += 1,
            }
        }
    }

    /// The single occupancy predicate for run naming (D4): staged first (the
    /// residual flow owns those names), then `app_dir` top-level and
    /// `adhoc/` record paths via lstat (dangling links included), in-memory
    /// app names, any in-memory program name, and the program names defined
    /// by registered records not yet loaded.
    fn candidate_status(&self, name: &str) -> Occupancy {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        {
            let st = self.state.lock().unwrap();
            if st.staged.contains_key(name) {
                return Occupancy::Staged;
            }
            for path in [
                registry::link_path(&config, &config_dir, name),
                registry::adhoc_link_path(&config, &config_dir, name),
            ] {
                if let Ok(md) = std::fs::symlink_metadata(&path)
                    && (md.is_file() || md.file_type().is_symlink())
                {
                    return Occupancy::Taken;
                }
            }
            if st.apps.iter().any(|a| a.name == name) {
                return Occupancy::Taken;
            }
            // Any program name, regardless of its owner.
            if st.programs.contains_key(name) {
                return Occupancy::Taken;
            }
        }
        // Registered-but-not-loaded records still occupy their program names
        // (a same-name program of another app is a suffix/conflict trigger).
        let Ok(listed) = registry::list(&config, &config_dir) else {
            return Occupancy::Free;
        };
        for l in listed.iter().filter(|l| l.broken.is_none()) {
            if let Ok(r) = registry::resolve_listed(&config, l)
                && r.programs.iter().any(|p| p.name == name)
            {
                return Occupancy::Taken;
            }
        }
        Occupancy::Free
    }

    /// Every name the default-name suffix search must consider: staged names,
    /// in-memory apps/programs, record stems and the program names defined by
    /// registered records.
    fn occupied_names(&self) -> HashSet<String> {
        let (config, config_dir, mut names) = {
            let st = self.state.lock().unwrap();
            let names: HashSet<String> = st
                .staged
                .keys()
                .chain(st.apps.iter().map(|a| &a.name))
                .chain(st.programs.keys())
                .cloned()
                .collect();
            (st.config.clone(), st.config_dir.clone(), names)
        };
        if let Ok(listed) = registry::list(&config, &config_dir) {
            for l in listed.iter().filter(|l| l.broken.is_none()) {
                names.insert(l.name.clone());
                if let Ok(r) = registry::resolve_listed(&config, l) {
                    names.extend(r.programs.into_iter().map(|p| p.name));
                }
            }
        }
        names
    }

    /// Highest `k` among occupied names matching exactly `<base>-<k>`; 0 when
    /// none exists (add-standalone-programs D4: N = max + 1, never the first
    /// free gap).
    fn max_suffix(&self, base: &str) -> u32 {
        let prefix = format!("{base}-");
        self.occupied_names()
            .iter()
            .filter_map(|n| n.strip_prefix(&prefix))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .filter_map(|s| s.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
    }

    /// True when `name` is registered at the `app_dir` top level (a compose
    /// product or an external link). `--force` must not rewrite it.
    fn top_level_record_exists(&self, name: &str) -> bool {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let path = registry::link_path(&config, &config_dir, name);
        std::fs::symlink_metadata(&path)
            .map(|md| md.is_file() || md.file_type().is_symlink())
            .unwrap_or(false)
    }

    fn top_level_overwrite_message(&self, name: &str) -> String {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let top = registry::link_path(&config, &config_dir, name);
        format!(
            "program {name:?} is registered at the app_dir top level ({}) — run \
             `ak remove {name}` first or use `ak compose up`; `--force` only \
             covers the run products in app_dir/adhoc/",
            top.display()
        )
    }

    /// True when `app_dir/adhoc/<name>.toml` exists (a run product; dangling
    /// links included). `--force` only overwrites this area.
    fn adhoc_record_exists(&self, name: &str) -> bool {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let path = registry::adhoc_link_path(&config, &config_dir, name);
        std::fs::symlink_metadata(&path)
            .map(|md| md.is_file() || md.file_type().is_symlink())
            .unwrap_or(false)
    }

    /// Render + validate the ad-hoc definition without touching disk or
    /// processes; returns the record path and the rendered text.
    fn render_adhoc(
        &self,
        spec: &AdhocSpec,
        name: &str,
    ) -> std::result::Result<(PathBuf, String), AdhocUpError> {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let work_dir = match &spec.work_dir {
            Some(w) => w.clone(),
            None => std::env::current_dir().map_err(|e| {
                AdhocUpError::Validation(format!("cannot read the current directory: {e}"))
            })?,
        };
        let opts = registry::AddOptions {
            name: Some(name.to_string()),
            desc: spec.desc.clone(),
            restart: spec.restart,
            restart_backoff: spec.restart_backoff,
            priority: None,
            args: None,
            args_argv: Some(spec.args.clone()),
            env: if spec.env.is_empty() {
                None
            } else {
                Some(spec.env.clone())
            },
            workdir: Some(work_dir.clone()),
        };
        let scaf = registry::ScaffoldSpec {
            command: spec.command.clone(),
            args: spec.args.clone(),
            env: spec.env.clone(),
            work_dir,
            health_check: spec.health_check.clone(),
        };
        // A run product is a standalone program record: no `[app]` (except a
        // desc-only metadata table) and the run flags live on the
        // program table (add-standalone-programs D2).
        let text = registry::render_scaffold(name, &scaf, &opts, true)
            .map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?;
        // Validate the rendered config against the current registry (round-trip).
        let raw: crate::config::AppRaw = toml::from_str(&text).map_err(|e| {
            AdhocUpError::Validation(format!("rendered config is not valid TOML: {e}"))
        })?;
        // Run products live in `app_dir/adhoc/` (add-compose-up D1).
        let target = registry::adhoc_link_path(&config, &config_dir, name);
        let resolved = config::resolve_standalone(&target, &raw, config.app_default.as_ref())
            .map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?;
        let existing = registry::list(&config, &config_dir)
            .map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?;
        let mut all = Vec::new();
        for l in &existing {
            // The target record is being rewritten; everything else is a
            // competing registration (cross-name uniqueness is validated).
            if l.name == name {
                continue;
            }
            all.push(
                registry::resolve_listed(&config, l)
                    .map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?,
            );
        }
        all.push(resolved);
        config::validate_all(&all).map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?;
        Ok((target, text))
    }

    /// `AdhocUp`: validate → stage the placeholder → insert the staged record
    /// and `ManagedProgram` → spawn → reply. Never waits: the caller polls.
    ///
    /// Refuse-run-existing-app: a same-name app is refused with `Conflict`
    /// unless `--force` is given. With `--force` the overwrite path
    /// ([`Self::adhoc_force`]) compares the rendered text with the record on
    /// disk: identical content is a no-op (`unchanged`), different content is
    /// atomically rewritten and the old process stopped before the new one is
    /// started (`landed`). A same-name app that is staged but not yet committed
    /// is the residual (failed-commit) case (D4) and `--force` does not take it
    /// over.
    fn cmd_adhoc_up(&self, spec: &AdhocSpec) -> std::result::Result<AdhocUpResult, AdhocUpError> {
        let chosen = self.resolve_adhoc_name(spec)?;
        let name = chosen.name;
        let auto_named = chosen.auto_named;
        // Residual check (D4): a same-name staged app that already started but
        // whose commit failed. Report it instead of restarting; `--force` does
        // not take over the residual (refuse-run-existing-app D8).
        {
            let st = self.state.lock().unwrap();
            if let Some(s) = st.staged.get(&name) {
                let pid = st
                    .programs
                    .get(s.programs.first().map(String::as_str).unwrap_or_default())
                    .and_then(|p| p.pid());
                let has_health = st
                    .programs
                    .get(s.programs.first().map(String::as_str).unwrap_or_default())
                    .map(|p| p.def.health.is_some())
                    .unwrap_or(false);
                return Ok(AdhocUpResult {
                    app: s.app.clone(),
                    program: s.programs.first().cloned().unwrap_or_default(),
                    config_path: s.target.display().to_string(),
                    pid,
                    estimate_secs: 0.0,
                    has_health,
                    register_only: false,
                    residual: true,
                    unchanged: false,
                    landed: false,
                    standalone: true,
                    auto_named,
                });
            }
        }
        // `--force` targets the explicit name (or the stem) exactly: only an
        // existing run product in `adhoc/` takes the overwrite path. A
        // missing record is a fresh standalone registration under that name
        // (a top-level record or a cross-app program-name collision is
        // refused by name resolution/validation).
        if spec.force && self.adhoc_record_exists(&name) {
            return self.adhoc_force(spec, &name, auto_named);
        }
        // Render + validate the NEW definition before touching anything: a
        // failure here must not disturb the existing record or process.
        let (target, text) = self.render_adhoc(spec, &name)?;
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        // Write the placeholder BEFORE spawning: a failure here must not start
        // any process (app-registry spec). Run products stage into `adhoc/`.
        let placeholder =
            registry::stage_placeholder(&config, &config_dir, &name, &text, registry::Origin::Run)
                .map_err(|e| AdhocUpError::Stage(format!("{e:#}")))?;
        // Register-only (`--restart=no`, D8): no startup judgement, no spawn.
        let raw: crate::config::AppRaw = match toml::from_str(&text) {
            Ok(r) => r,
            Err(e) => {
                registry::discard_placeholder(&config, &config_dir, &name, registry::Origin::Run);
                return Err(AdhocUpError::Validation(format!("{e}")));
            }
        };
        let resolved = match config::resolve_standalone(&target, &raw, config.app_default.as_ref())
        {
            Ok(r) => r,
            Err(e) => {
                registry::discard_placeholder(&config, &config_dir, &name, registry::Origin::Run);
                return Err(AdhocUpError::Validation(format!("{e:#}")));
            }
        };
        // Identity feasibility, before the placeholder is ever spawned.
        if let Err(e) = config::check_identity_feasible(&resolved) {
            registry::discard_placeholder(&config, &config_dir, &name, registry::Origin::Run);
            return Err(AdhocUpError::Validation(format!("{e:#}")));
        }
        let estimate = self.startup_estimate_secs(&resolved);
        let program = resolved.programs[0].name.clone();
        let staged = StagedApp {
            app: name.clone(),
            programs: vec![program.clone()],
            text,
            target: target.clone(),
            placeholder: placeholder.clone(),
            origin: registry::Origin::Run,
            resolved: resolved.clone(),
            committed: false,
        };
        let pid = {
            let mut st = self.state.lock().unwrap();
            let log_dir = config::resolve_path(&st.config.daemon.log_dir, &st.config_dir);
            let daemon_buffer = st.config.daemon.log_buffer_bytes();
            let budget = effective_log_buffer_bytes(&resolved.programs[0], daemon_buffer);
            let mut mp = ManagedProgram::new(resolved.programs[0].clone(), log_dir, budget);
            if !spec.register_only {
                mp.spawn();
            }
            let pid = mp.pid();
            st.programs.insert(program.clone(), mp);
            st.staged.insert(name.clone(), staged);
            pid
        };
        // A newly staged program may need its health task registered.
        self.sync_health_tasks();
        Ok(AdhocUpResult {
            app: name,
            program,
            config_path: target.display().to_string(),
            pid,
            estimate_secs: estimate,
            has_health: resolved.programs[0].health.is_some(),
            register_only: spec.register_only,
            residual: false,
            unchanged: false,
            landed: false,
            standalone: true,
            auto_named,
        })
    }

    /// The program in memory that belongs to app `name`, if any. A same-name
    /// app's program is keyed by its reported program name, which need not be
    /// the app name for a hand-written record.
    fn adhoc_program<'a>(st: &'a SupervisorState, name: &str) -> Option<&'a ManagedProgram> {
        st.programs
            .get(name)
            .or_else(|| st.programs.values().find(|p| p.def.owner() == Some(name)))
    }

    /// `--force` overwrite of an existing run product (refuse-run-existing-app
    /// D4, add-standalone-programs D5). Validation runs first (a failure
    /// touches nothing), the target must be our own `adhoc/` file (`--force`
    /// does not bypass the guard), and the rendered text is compared with the
    /// record byte for byte:
    ///
    /// - identical → `unchanged`: no write, no stop, no spawn; existing pid;
    /// - different → placeholder + atomic rename lands the new record, then the
    ///   old program is stopped and the new definition started (`--restart=no`
    ///   stops only, without spawning) → `landed`.
    ///
    /// A top-level record is never an overwrite target: the caller's name
    /// resolution already refused it; the guard below keeps the invariant.
    fn adhoc_force(
        &self,
        spec: &AdhocSpec,
        name: &str,
        auto_named: bool,
    ) -> std::result::Result<AdhocUpResult, AdhocUpError> {
        let (target, text) = self.render_adhoc(spec, name)?;
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        // Registry partition (add-compose-up D1 / BREAKING): `--force` may only
        // rewrite the run's own product area. A same-name record at the
        // app_dir top level — a compose snapshot, a scaffold generation or an
        // external deployment link — is refused no matter its shape; the fix
        // is `ak remove <name>` or `ak compose up`.
        let top = registry::link_path(&config, &config_dir, name);
        if let Ok(md) = std::fs::symlink_metadata(&top)
            && (md.is_file() || md.file_type().is_symlink())
        {
            return Err(AdhocUpError::Validation(
                self.top_level_overwrite_message(name),
            ));
        }
        // An external/hand-written record inside the adhoc area is never
        // clobbered either, `--force` or not.
        let dir = registry::app_dir(&config, &config_dir);
        registry::guard_scaffold_overwrite(&target, &dir, name, registry::Origin::Run)
            .map_err(|e| AdhocUpError::Validation(format!("{e:#}")))?;
        // Byte comparison against the record on disk (a missing or unreadable
        // record counts as "different": there is nothing to preserve).
        let old_text = std::fs::read_to_string(&target).ok();
        // Only our own generation may be overwritten: a hand-written record in
        // `adhoc/` carries no run/compose scaffold header (D5/app-registry
        // 「--force 强制覆盖」: 手工文件仍被拒绝).
        if let Some(old) = &old_text
            && !is_generated_record(old)
        {
            return Err(AdhocUpError::Validation(format!(
                "program {name:?} at {} was not generated by `ak run` — `--force` only \
                 overwrites run products; run `ak remove {name}` first or keep the \
                 hand-written record",
                target.display()
            )));
        }
        if old_text.as_deref() == Some(text.as_str()) {
            let st = self.state.lock().unwrap();
            let pid = Self::adhoc_program(&st, name).and_then(|p| p.pid());
            let has_health = Self::adhoc_program(&st, name)
                .map(|p| p.def.health.is_some())
                .unwrap_or(false);
            return Ok(AdhocUpResult {
                app: name.to_string(),
                program: name.to_string(),
                config_path: target.display().to_string(),
                pid,
                estimate_secs: 0.0,
                has_health,
                register_only: spec.register_only,
                residual: false,
                unchanged: true,
                landed: false,
                standalone: true,
                auto_named,
            });
        }
        // Different: land the new record atomically (placeholder + rename)
        // before touching any process. Run products stage into `adhoc/`.
        let _placeholder =
            registry::stage_placeholder(&config, &config_dir, name, &text, registry::Origin::Run)
                .map_err(|e| AdhocUpError::Stage(format!("{e:#}")))?;
        let raw: crate::config::AppRaw = match toml::from_str(&text) {
            Ok(r) => r,
            Err(e) => {
                registry::discard_placeholder(&config, &config_dir, name, registry::Origin::Run);
                return Err(AdhocUpError::Validation(format!("{e}")));
            }
        };
        let resolved = match config::resolve_standalone(&target, &raw, config.app_default.as_ref())
        {
            Ok(r) => r,
            Err(e) => {
                registry::discard_placeholder(&config, &config_dir, name, registry::Origin::Run);
                return Err(AdhocUpError::Validation(format!("{e:#}")));
            }
        };
        // Identity feasibility, before the record is landed or any old process
        // is stopped (process-management spec: 执行前拦截).
        if let Err(e) = config::check_identity_feasible(&resolved) {
            registry::discard_placeholder(&config, &config_dir, name, registry::Origin::Run);
            return Err(AdhocUpError::Validation(format!("{e:#}")));
        }
        match registry::commit_staged(&config, &config_dir, name, &text, registry::Origin::Run) {
            // A racing writer landed identical content: treat as unchanged.
            Ok(o) if o.unchanged() => {
                let st = self.state.lock().unwrap();
                let pid = Self::adhoc_program(&st, name).and_then(|p| p.pid());
                return Ok(AdhocUpResult {
                    app: name.to_string(),
                    program: name.to_string(),
                    config_path: target.display().to_string(),
                    pid,
                    estimate_secs: 0.0,
                    has_health: resolved.programs[0].health.is_some(),
                    register_only: spec.register_only,
                    residual: false,
                    unchanged: true,
                    landed: false,
                    standalone: true,
                    auto_named,
                });
            }
            Ok(_) => {}
            Err(e) => {
                registry::discard_placeholder(&config, &config_dir, name, registry::Origin::Run);
                return Err(AdhocUpError::Stage(format!("{e:#}")));
            }
        }
        let estimate = self.startup_estimate_secs(&resolved);
        let program = resolved.programs[0].name.clone();
        let pid = {
            let mut st = self.state.lock().unwrap();
            let log_dir = config::resolve_path(&st.config.daemon.log_dir, &st.config_dir);
            let daemon_buffer = st.config.daemon.log_buffer_bytes();
            // Stop and drop every process of the old definition (the record is
            // already the new one), then install the new program.
            let stale: Vec<String> = st
                .programs
                .iter()
                .filter(|(k, p)| k.as_str() == name || p.def.owner() == Some(name))
                .map(|(k, _)| k.clone())
                .collect();
            for key in stale {
                if let Some(mut old) = st.programs.remove(&key) {
                    old.stop();
                }
            }
            let budget = effective_log_buffer_bytes(&resolved.programs[0], daemon_buffer);
            let mut mp = ManagedProgram::new(resolved.programs[0].clone(), log_dir, budget);
            if !spec.register_only {
                mp.spawn();
            }
            let pid = mp.pid();
            st.programs.insert(program.clone(), mp);
            // A run product is a standalone program: never an AppRecord, even
            // when the old definition was a transitional app-owned record.
            st.apps.retain(|a| a.name != name);
            pid
        };
        self.sync_health_tasks();
        Ok(AdhocUpResult {
            app: name.to_string(),
            program,
            config_path: target.display().to_string(),
            pid,
            estimate_secs: estimate,
            has_health: resolved.programs[0].health.is_some(),
            register_only: spec.register_only,
            residual: false,
            unchanged: false,
            landed: true,
            standalone: true,
            auto_named,
        })
    }

    /// Upper bound (seconds) a caller should wait for the startup judgement
    /// (D5): `startsecs` alone without a health check; otherwise
    /// `startsecs + health_start_period + health_interval × health_retries`.
    /// The app-level value is the max over its programs.
    fn startup_estimate_secs(&self, resolved: &ResolvedApp) -> f64 {
        resolved
            .programs
            .iter()
            .map(program_estimate_secs)
            .fold(0.0_f64, f64::max)
    }

    /// `AdhocCommit`: rename the placeholder onto the record, drop the staged
    /// entry and — only for a compose product — add the app to `apps`. On a
    /// rename failure the process is kept running and a partial-failure
    /// result is returned (D4). Shared by the run and the compose-up
    /// pipelines — the staged entry carries the record area
    /// ([`StagedApp::origin`]); a run product (`standalone`) never becomes an
    /// AppRecord (add-standalone-programs D2).
    fn cmd_adhoc_commit(&self, name: &str) -> Result<AdhocCommitResult> {
        let (config, config_dir, staged) = {
            let st = self.state.lock().unwrap();
            let Some(s) = st.staged.get(name) else {
                bail!("program {name:?} is not staged (nothing to commit)");
            };
            (st.config.clone(), st.config_dir.clone(), s.clone())
        };
        let pid = {
            let st = self.state.lock().unwrap();
            staged
                .programs
                .first()
                .and_then(|p| st.programs.get(p))
                .and_then(|p| p.pid())
        };
        let outcome =
            registry::commit_staged(&config, &config_dir, name, &staged.text, staged.origin);
        let (partial, partial_reason, unchanged) = match outcome {
            Ok(o) => {
                // Persisted: clear the staged entry and, for an app record,
                // register it. Run products stay standalone (owner-less).
                let mut st = self.state.lock().unwrap();
                st.staged.remove(name);
                if !staged.resolved.standalone && !st.apps.iter().any(|a| a.name == staged.app) {
                    st.apps.push(AppRecord {
                        name: staged.resolved.name.clone(),
                        path: staged.resolved.path.clone(),
                        desc: staged.resolved.desc.clone(),
                        priority: staged.resolved.priority,
                    });
                }
                (false, String::new(), o.unchanged())
            }
            Err(e) => {
                // Keep the process and the staged entry; mark it committed so a
                // later retry does not re-start it. Report partial failure.
                let mut st = self.state.lock().unwrap();
                if let Some(s) = st.staged.get_mut(name) {
                    s.committed = false;
                }
                (true, e.to_string(), false)
            }
        };
        Ok(AdhocCommitResult {
            app: staged.app.clone(),
            program: staged.programs.first().cloned().unwrap_or_default(),
            config_path: staged.target.display().to_string(),
            pid,
            unchanged,
            partial,
            partial_reason,
            config_text: staged.text.clone(),
        })
    }

    /// `AdhocAbort`: stop and drop the staged programs (in reverse spawn order
    /// — add-compose-up D4's rollback rule; a run stages exactly one), delete
    /// the placeholder, clear the staged entry. Used when a startup judgement
    /// fails.
    fn cmd_adhoc_abort(&self, name: &str) -> Result<String> {
        let (config, config_dir, staged) = {
            let st = self.state.lock().unwrap();
            let Some(s) = st.staged.get(name) else {
                bail!("program {name:?} is not staged (nothing to abort)");
            };
            (st.config.clone(), st.config_dir.clone(), s.clone())
        };
        {
            let mut st = self.state.lock().unwrap();
            for program in staged.programs.iter().rev() {
                if let Some(mut p) = st.programs.remove(program) {
                    p.stop();
                }
            }
            st.staged.remove(name);
        }
        registry::discard_placeholder(&config, &config_dir, name, staged.origin);
        self.sync_health_tasks();
        Ok(format!(
            "program {} aborted (not registered)",
            staged
                .programs
                .first()
                .cloned()
                .unwrap_or_else(|| name.to_string())
        ))
    }

    // -- compose up (add-compose-up D2/D3/D4/D5) ------------------------------

    /// The read-only compose-up preview (add-compose-up D3): classify the
    /// same-name situation for `rendered`. Called on HTTP threads — it only
    /// locks the state briefly and reads the registry; nothing is written and
    /// no process is touched.
    pub fn compose_preview(
        &self,
        name: &str,
        rendered: &str,
    ) -> std::result::Result<ComposePreview, String> {
        let raw: crate::config::AppRaw =
            toml::from_str(rendered).map_err(|e| format!("rendered snapshot: {e}"))?;
        let declared: Vec<String> = raw.program.keys().cloned().collect();
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let target = registry::link_path(&config, &config_dir, name);
        let resolved = config::resolve_app(name, &target, &raw, config.app_default.as_ref())
            .map_err(|e| format!("{e:#}"))?;
        let warnings = config::check_identity_feasible(&resolved).map_err(|e| format!("{e:#}"))?;
        let mut preview = self.classify_compose(name, rendered, declared);
        preview.warnings = warnings;
        Ok(preview)
    }

    /// Classify a same-name compose-up submission against the registry (D3).
    /// Read-only; the authoritative use is inside the `ComposeUp` command
    /// handler (control-plane spec: 同名判定 SHALL 在守护进程命令处理路径完成 —
    /// the preview is advisory only, this re-judgment closes the race with
    /// apply/rescan).
    ///
    /// - top-level symlink or multi-link hard link → `external-refused`
    ///   (never rewritten, `--force` included);
    /// - top-level real file → `identical` (byte-equal) or `needs-update`
    ///   (diff summary attached);
    /// - a record in `adhoc/` → `adhoc-takeover` (a link there is still
    ///   external and refused);
    /// - nothing → `fresh`.
    fn classify_compose(
        &self,
        name: &str,
        rendered: &str,
        declared: Vec<String>,
    ) -> ComposePreview {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        let top = registry::link_path(&config, &config_dir, name);
        let adhoc = registry::adhoc_link_path(&config, &config_dir, name);
        let top_is_record = std::fs::symlink_metadata(&top)
            .map(|md| md.is_file() || md.file_type().is_symlink())
            .unwrap_or(false);
        let (class, record_path, diff, hint) = if top_is_record {
            if registry::is_external_record(&top) {
                (
                    ComposeClass::ExternalRefused,
                    top.clone(),
                    Vec::new(),
                    format!(
                        "app {name:?} is registered from an external deployment config — run \
                         `ak remove {name}` first; `--force` is not honored for external records"
                    ),
                )
            } else {
                let old = std::fs::read_to_string(&top).ok();
                if old.as_deref() == Some(rendered) {
                    (
                        ComposeClass::Identical,
                        top.clone(),
                        Vec::new(),
                        String::new(),
                    )
                } else {
                    let d = diff_summary(old.as_deref(), rendered);
                    (ComposeClass::NeedsUpdate, top.clone(), d, String::new())
                }
            }
        } else if std::fs::symlink_metadata(&adhoc).is_ok() {
            if registry::is_external_record(&adhoc) {
                (
                    ComposeClass::ExternalRefused,
                    adhoc.clone(),
                    Vec::new(),
                    format!(
                        "app {name:?} is registered via a link in app_dir/adhoc/ — run \
                         `ak remove {name}` first; `--force` is not honored for external records"
                    ),
                )
            } else {
                (
                    ComposeClass::AdhocTakeover,
                    adhoc.clone(),
                    Vec::new(),
                    String::new(),
                )
            }
        } else {
            (ComposeClass::Fresh, top.clone(), Vec::new(), String::new())
        };
        let programs = {
            let st = self.state.lock().unwrap();
            let mut ps: Vec<ComposeProgramInfo> = st
                .programs
                .values()
                .filter(|p| p.def.owner() == Some(name))
                .map(|p| ComposeProgramInfo {
                    program: p.def.name.clone(),
                    state: p.state().to_string(),
                    pid: p.pid(),
                    user_stopped: p.user_stopped() || st.user_stopped.contains(&p.def.name),
                })
                .collect();
            ps.sort_by(|a, b| a.program.cmp(&b.program));
            ps
        };
        ComposePreview {
            class,
            record_path,
            declared,
            diff,
            hint,
            programs,
            warnings: Vec::new(),
        }
    }

    /// `ComposeUp`: the fast turn — render + validate + classify, then either
    /// refuse (zero side effects), ensure-running (`identical`, D5) or stage +
    /// spawn the whole declaration (execute path, D4). Never waits: the caller
    /// polls every program ([`ComposeWaitTracker`]) and then commits/aborts
    /// through the shared staged machinery.
    fn cmd_compose_up(
        &self,
        req: &ComposeUpRequest,
    ) -> std::result::Result<ComposeUpStaged, ComposeUpError> {
        // 1. Render + validate the declaration — the same pure function the
        //    preview uses (naming, reserved words, schema, relative paths,
        //    bare-command resolution against the CALLER's PATH).
        let rendered = config::render_declaration_with_vars(
            &req.content,
            &req.base_dir,
            &req.name,
            req.caller_path.as_deref(),
            &req.vars,
        )
        .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;
        let name = req.name.clone();
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        {
            let st = self.state.lock().unwrap();
            if st.staged.contains_key(&name) {
                return Err(ComposeUpError::Validation(format!(
                    "app {name:?} is staged but not committed — finish or abort the pending \
                     registration first (`ak run` reports it as residual)"
                )));
            }
        }
        let target = registry::link_path(&config, &config_dir, &name);
        // 2. Cross-app validation against the live registry: the same-name
        //    record is replaced, every other app must accept the new program
        //    names (the same gate `ak run` renders through).
        let raw: crate::config::AppRaw = toml::from_str(&rendered)
            .map_err(|e| ComposeUpError::Validation(format!("rendered snapshot: {e}")))?;
        let resolved = config::resolve_app(&name, &target, &raw, config.app_default.as_ref())
            .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;
        // Identity feasibility: a daemon that cannot switch to the requested
        // account must refuse before anything is written or started, never
        // fall into the spawn-failure restart loop (process-management spec).
        let warnings = config::check_identity_feasible(&resolved)
            .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;
        for w in &warnings {
            warn!("{w}");
        }
        let existing = registry::list(&config, &config_dir)
            .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;
        let mut all = Vec::new();
        for l in &existing {
            if l.name == name {
                continue; // replaced by the new definition
            }
            let (r, _) = crate::config::AppRaw::load(&l.path)
                .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;
            all.push(
                config::resolve_app(&l.name, &l.path, &r, config.app_default.as_ref())
                    .map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?,
            );
        }
        all.push(resolved.clone());
        config::validate_all(&all).map_err(|e| ComposeUpError::Validation(format!("{e:#}")))?;

        // 3. Classify (authoritative — see [`Self::classify_compose`]).
        let declared = resolved.programs.iter().map(|p| p.name.clone()).collect();
        let mut preview = self.classify_compose(&name, &rendered, declared);
        preview.warnings = warnings;
        match preview.class {
            ComposeClass::ExternalRefused => {
                return Err(ComposeUpError::Conflict(Box::new(preview)));
            }
            c if matches!(c, ComposeClass::NeedsUpdate | ComposeClass::AdhocTakeover)
                && !req.force =>
            {
                return Err(ComposeUpError::Conflict(Box::new(preview)));
            }
            ComposeClass::Identical => {
                // D5: no disk write; pull up what the daemon start rules pull
                // up; user stop records are never touched by `up`.
                let (waits, skipped) = self.ensure_running_app(&name)?;
                return Ok(ComposeUpStaged {
                    config_path: target.display().to_string(),
                    app: name,
                    identical: true,
                    unchanged: waits.is_empty(),
                    waits,
                    skipped,
                    warnings: preview.warnings.clone(),
                });
            }
            _ => {}
        }
        // 4. Execute: fresh / needs-update+force / adhoc-takeover+force.
        self.compose_execute(req, &name, &rendered, resolved, &preview, &target)
    }

    /// The execute path (D4): stop the same-name app's programs (takeover also
    /// deletes the `adhoc/` record first), stage the top-level placeholder,
    /// spawn the whole declaration in dependency order and report the waits.
    fn compose_execute(
        &self,
        _req: &ComposeUpRequest,
        name: &str,
        rendered: &str,
        resolved: ResolvedApp,
        preview: &ComposePreview,
        target: &Path,
    ) -> std::result::Result<ComposeUpStaged, ComposeUpError> {
        let (config, config_dir) = {
            let st = self.state.lock().unwrap();
            (st.config.clone(), st.config_dir.clone())
        };
        // Takeover: delete the run product's record BEFORE anything new is
        // staged (control-plane spec: 收编分支先删除 adhoc/ 记录).
        if preview.class == ComposeClass::AdhocTakeover {
            registry::remove(&config, &config_dir, name)
                .map_err(|e| ComposeUpError::Stage(format!("{e:#}")))?;
        }
        // Stop and drop every process of the same-name app (needs-update and
        // takeover both replace the whole definition).
        {
            let mut st = self.state.lock().unwrap();
            let stale: Vec<String> = st
                .programs
                .iter()
                .filter(|(k, p)| k.as_str() == name || p.def.owner() == Some(name))
                .map(|(k, _)| k.clone())
                .collect();
            for key in stale.iter().rev() {
                if let Some(mut old) = st.programs.remove(key) {
                    old.stop();
                }
            }
        }
        self.sync_health_tasks();
        // Stage the placeholder BEFORE spawning: a failure here must not start
        // any process (app-registry spec). Compose products land at the top
        // level.
        let placeholder = registry::stage_placeholder(
            &config,
            &config_dir,
            name,
            rendered,
            registry::Origin::Compose,
        )
        .map_err(|e| ComposeUpError::Stage(format!("{e:#}")))?;
        // Spawn ALL eligible programs in dependency order — the batch
        // semantics of the daemon start (start_eligible) with the compose
        // skip rules: `no` is never pulled up; `unless-stopped` honors the
        // user stop record. Programs are created even when skipped so the
        // projection shows the whole app.
        let mut waits = Vec::new();
        let mut skipped = Vec::new();
        let mut staged_programs = Vec::new();
        {
            let mut st = self.state.lock().unwrap();
            let log_dir = config::resolve_path(&st.config.daemon.log_dir, &st.config_dir);
            let daemon_buffer = st.config.daemon.log_buffer_bytes();
            for pname in declaration_order(&resolved.programs) {
                let Some(def) = resolved.programs.iter().find(|p| p.name == pname) else {
                    continue;
                };
                let user_stopped = st.user_stopped.contains(&pname);
                if !def.restart.pulls_up(user_stopped) {
                    let reason = if def.restart == crate::config::RestartPolicy::No {
                        format!(
                            "restart=no: not pulled up (start it with `ak start {name} {pname}`)"
                        )
                    } else {
                        format!(
                            "user stop record kept it stopped (`ak start {name} {pname}` pulls it up)"
                        )
                    };
                    skipped.push(ComposeSkip {
                        program: pname.clone(),
                        reason,
                    });
                    let budget = effective_log_buffer_bytes(def, daemon_buffer);
                    st.programs.insert(
                        pname.clone(),
                        ManagedProgram::new(def.clone(), log_dir.clone(), budget),
                    );
                    staged_programs.push(pname);
                    continue;
                }
                let budget = effective_log_buffer_bytes(def, daemon_buffer);
                let mut mp = ManagedProgram::new(def.clone(), log_dir.clone(), budget);
                mp.spawn();
                waits.push(ComposeWait {
                    program: pname.clone(),
                    estimate_secs: program_estimate_secs(def),
                });
                st.programs.insert(pname.clone(), mp);
                staged_programs.push(pname);
            }
            st.staged.insert(
                name.to_string(),
                StagedApp {
                    app: name.to_string(),
                    programs: staged_programs,
                    text: rendered.to_string(),
                    target: target.to_path_buf(),
                    placeholder: placeholder.clone(),
                    origin: registry::Origin::Compose,
                    resolved: resolved.clone(),
                    committed: false,
                },
            );
        }
        self.sync_health_tasks();
        Ok(ComposeUpStaged {
            app: name.to_string(),
            config_path: target.display().to_string(),
            identical: false,
            unchanged: false,
            waits,
            skipped,
            warnings: preview.warnings.clone(),
        })
    }

    /// `identical` submission (D5): no disk write; pull up the app's programs
    /// that the daemon start rules pull up — `no` never, `unless-stopped` only
    /// without a user stop record (reported as a notice), `always`/
    /// `on-failure` always. The start rules reach the daemon-boot state where
    /// every loaded program is `stopped`, so a program that has since dropped
    /// to `exited` on its own (e.g. `on-failure` with an expected exit code)
    /// is pulled exactly as a boot would pull it; `fatal` is left alone (a
    /// convergence command must not relaunch a program that exhausted its
    /// start retries — the notice points at an explicit start). The user stop
    /// records themselves are never written or cleared by `up` (it is a
    /// deployment convergence, not a program-level start).
    fn ensure_running_app(
        &self,
        name: &str,
    ) -> std::result::Result<(Vec<ComposeWait>, Vec<ComposeSkip>), ComposeUpError> {
        let mut st = self.state.lock().unwrap();
        if !st.apps.iter().any(|a| a.name == name) {
            return Err(ComposeUpError::Validation(format!(
                "app {name:?} is registered but not loaded — run `ak config --reload` first"
            )));
        }
        let order = Self::app_program_order(&st, name).map_err(ComposeUpError::Validation)?;
        let mut waits = Vec::new();
        let mut skipped = Vec::new();
        for pname in order {
            let Some(p) = st.programs.get(&pname) else {
                continue;
            };
            match p.state() {
                // Already up (or on its way there).
                ProgramState::Running | ProgramState::Starting => {}
                ProgramState::Backoff => skipped.push(ComposeSkip {
                    program: pname.clone(),
                    reason: "auto-restart pending (backoff)".into(),
                }),
                // A fatal program is re-pulled only by an explicit start;
                // `stopping` is transient and settles on its own.
                ProgramState::Fatal | ProgramState::Stopping => skipped.push(ComposeSkip {
                    program: pname.clone(),
                    reason: format!(
                        "program is {} (an explicit `ak start {name} {pname}` pulls it up)",
                        p.state()
                    ),
                }),
                // The daemon start rules pull `stopped` programs; a program
                // that exited on its own is in the same "not running, no user
                // stop record" shape a boot would load, so the identical
                // policy/record gates apply (spec: identical 提交无操作或补拉起).
                ProgramState::Stopped | ProgramState::Exited => {
                    let record_kept = p.user_stopped() || st.user_stopped.contains(&pname);
                    if record_kept {
                        skipped.push(ComposeSkip {
                            program: pname.clone(),
                            reason: format!(
                                "user stop record kept it stopped (`ak start {name} {pname}` pulls it up)"
                            ),
                        });
                        continue;
                    }
                    if !p.def.restart.pulls_up(st.user_stopped.contains(&pname)) {
                        skipped.push(ComposeSkip {
                            program: pname.clone(),
                            reason: format!(
                                "restart=no: not pulled up (start it with `ak start {name} {pname}`)"
                            ),
                        });
                        continue;
                    }
                    let estimate = program_estimate_secs(&p.def);
                    let p = st.programs.get_mut(&pname).unwrap();
                    p.clear_fatal();
                    p.spawn();
                    waits.push(ComposeWait {
                        program: pname,
                        estimate_secs: estimate,
                    });
                }
            }
        }
        Ok((waits, skipped))
    }

    /// `reload` now only detects: rescan and publish the pending preview.
    /// The `[webui]` section never enters pending — it is hot-applied here:
    /// publish the new intent to the console manager and wait (bounded) for
    /// convergence. A bind failure degrades to a note (Ok), while an invalid
    /// `[webui]` section fails the whole reload earlier via `detect`
    /// (load-time validation), leaving the running console untouched.
    fn cmd_reload(&self) -> Result<String> {
        let doc = self.detect(true)?;
        let mut out = render_pending(&doc);
        let config_path = self.config_path.lock().unwrap().clone();
        let (new_config, _) = DaemonConfig::load_or_default(&config_path)
            .map_err(|e| anyhow::anyhow!("reload aborted, daemon config invalid: {e:#}"))?;
        // Hand the published intent in so an unchanged `auto` token survives
        // the reload (design D4): the manager only rebinds when the intent
        // actually differs.
        let previous = self.webui.snapshot().intent;
        let generation = self
            .webui
            .set_desired(WebuiIntent::from_config(&new_config, Some(&previous)));
        // Degraded convergence is logged by the webui manager; the note is
        // appended to the reply below for the CLI caller.
        let (_, note) = self.webui.wait_applied(generation, WEBUI_CONVERGE_TIMEOUT);
        out.push_str(&format!("\nwebui: {note}"));
        Ok(out)
    }

    /// `apply`: detect fresh, then act on the in-scope part of the diff.
    fn cmd_apply(&self, scope: &ApplyScope, restart: bool) -> Result<String> {
        let det = self.detect_details()?;
        let result = self.apply_detection(&det, scope, restart)?;
        let s = render_apply(&result);
        Ok(s)
    }

    /// Like [`Self::detect`] but returns the loaded definitions so they can
    /// be applied (same isolation rules: broken apps keep their old config
    /// and stay in `failed`).
    fn detect_details(&self) -> Result<Detection> {
        let config_path = self.config_path.lock().unwrap().clone();
        let (new_config, _) = DaemonConfig::load_or_default(&config_path)
            .map_err(|e| anyhow::anyhow!("apply aborted, daemon config invalid: {e:#}"))?;
        let config_dir = self.state.lock().unwrap().config_dir.clone();
        let listed = registry::list(&new_config, &config_dir)?;
        let mut failed: Vec<String> = Vec::new();
        let mut new_records: Vec<AppRecord> = Vec::new();
        let mut resolved: Vec<ResolvedApp> = Vec::new();
        for l in &listed {
            // Same positional classification as bootstrap/detect: `adhoc/`
            // records are standalone programs and never app records.
            let what = if l.standalone {
                "standalone record"
            } else {
                "app"
            };
            if let Some(reason) = &l.broken {
                let st = self.state.lock().unwrap();
                failed.push(format!(
                    "{what}[{}] {}: {reason}",
                    l.name,
                    Self::kept_or_unloaded(&st, l)
                ));
                if !l.standalone
                    && let Some(old) = st.apps.iter().find(|a| a.name == l.name)
                {
                    new_records.push(old.clone());
                }
                continue;
            }
            match registry::resolve_listed(&new_config, l) {
                Ok(a) => {
                    // Same pre-spawn gate as bootstrap: an app the daemon
                    // cannot run under the requested identity keeps its old
                    // config instead of entering a restart loop.
                    match config::check_identity_feasible(&a) {
                        Ok(warnings) => {
                            for w in warnings {
                                warn!("{w}");
                            }
                        }
                        Err(e) => {
                            let st = self.state.lock().unwrap();
                            failed.push(format!(
                                "{what}[{}] {}: {e:#}",
                                l.name,
                                Self::kept_or_unloaded(&st, l)
                            ));
                            if !l.standalone
                                && let Some(old) = st.apps.iter().find(|a| a.name == l.name)
                            {
                                new_records.push(old.clone());
                            }
                            continue;
                        }
                    }
                    if !a.standalone {
                        new_records.push(AppRecord {
                            name: a.name.clone(),
                            path: a.path.clone(),
                            desc: a.desc.clone(),
                            priority: a.priority,
                        });
                    }
                    resolved.push(a);
                }
                Err(e) => {
                    let st = self.state.lock().unwrap();
                    failed.push(format!(
                        "{what}[{}] {}: {e:#}",
                        l.name,
                        Self::kept_or_unloaded(&st, l)
                    ));
                    if !l.standalone
                        && let Some(old) = st.apps.iter().find(|a| a.name == l.name)
                    {
                        new_records.push(old.clone());
                    }
                }
            }
        }
        if let Err(e) = config::validate_all(&resolved) {
            bail!("apply aborted, running config unchanged: cross-app validation failed: {e}");
        }
        // Staged apps are known (D1): a scoped/full apply must not treat their
        // programs as dropped while the ad-hoc commit is still in flight.
        self.merge_staged(&mut resolved, &mut new_records);
        Ok(Detection {
            config: new_config,
            resolved,
            records: new_records,
            failed,
        })
    }

    /// guard-remove-until-stopped D4: find the hand-deleted apps/programs the
    /// detection pass implies within `scope` and refuse the whole apply when
    /// any of them is still live (`running`/`starting`/`stopping`/`backoff`,
    /// the shared predicate from [`ProgramState::removable`]).
    ///
    /// A conflict aborts before any `stop` / `programs.remove` / rebuild, so
    /// no in-scope change (including `--restart`) takes effect. Disk deletions
    /// are not undone and the pending entry survives: a later apply after a
    /// stop performs them normally. Deletions outside `scope` never block.
    fn check_removable_deletions(&self, det: &Detection, scope: &ApplyScope) -> Result<()> {
        let st = self.state.lock().unwrap();
        let keep_apps: HashSet<&str> = det.records.iter().map(|r| r.name.as_str()).collect();
        let new_programs: HashMap<&str, HashSet<&str>> = det
            .resolved
            .iter()
            .map(|a| {
                (
                    a.name.as_str(),
                    a.programs.iter().map(|p| p.name.as_str()).collect(),
                )
            })
            .collect();
        let mut blockers: Vec<String> = Vec::new();
        // Standalone records carry no app name: a program belongs to one iff
        // the detection still defines it in a standalone record.
        let standalone_kept: HashSet<&str> = det
            .resolved
            .iter()
            .filter(|a| a.standalone)
            .flat_map(|a| a.programs.iter().map(|p| p.name.as_str()))
            .collect();
        for p in st.programs.values() {
            // A program is deleted when its whole app registration is gone, or
            // when the app survives but no longer defines it. A standalone
            // program is deleted when no standalone record defines it anymore.
            let deleted = if p.def.is_standalone() {
                !standalone_kept.contains(p.def.name.as_str())
            } else {
                match new_programs.get(p.def.owner().unwrap_or_default()) {
                    Some(names) => !names.contains(p.def.name.as_str()),
                    // Transitional: a run record created before the loader
                    // split may still be owned in memory while the disk
                    // position makes it standalone. Keep the program then.
                    None => {
                        !keep_apps.contains(p.def.owner().unwrap_or_default())
                            && !standalone_kept.contains(p.def.name.as_str())
                    }
                }
            };
            if !deleted {
                continue;
            }
            if !scope.matches(p.def.owner().unwrap_or_default(), &p.def.name) {
                continue;
            }
            let state = p.state();
            if !state.removable() {
                if p.def.is_standalone() {
                    blockers.push(format!("{} ({state})", p.def.name));
                } else {
                    blockers.push(format!("{}.{} ({state})", p.def.owner_label(), p.def.name));
                }
            }
        }
        if blockers.is_empty() {
            return Ok(());
        }
        blockers.sort();
        bail!(
            "apply refused, nothing was stopped or restarted: the deleted app/program(s) are \
             still live: {}; run `ak stop <app>` (or stop the program) first, then apply again \
             — the on-disk deletion is kept and stays pending meanwhile",
            blockers.join(", ")
        )
    }

    /// Mutate the running state per the detection and scope. Reuses the
    /// reload rules: changed programs are stopped, redefined and — when
    /// they were alive (running/starting) or waiting out a crash backoff —
    /// respawned; programs the user stopped stay stopped.
    fn apply_detection(
        &self,
        det: &Detection,
        scope: &ApplyScope,
        restart: bool,
    ) -> Result<ApplyResult> {
        let new_config = &det.config;
        let resolved = &det.resolved;
        let new_records = &det.records;
        // guard-remove-until-stopped D4: refuse the WHOLE batch before any
        // in-scope state change when a hand-deleted app/program still has a
        // live lifecycle. `--restart` does not exempt this check.
        self.check_removable_deletions(det, scope)?;
        let mut result = ApplyResult {
            errors: det.failed.clone(),
            ..ApplyResult::default()
        };
        // Which programs existed before (for app add/remove bookkeeping).
        let prior_apps: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.apps.iter().map(|a| a.name.clone()).collect()
        };

        {
            let mut st = self.state.lock().unwrap();
            let log_dir = config::resolve_path(&st.config.daemon.log_dir, &st.config_dir);
            // Apply resolves programs against `new_config` (det.config); a
            // daemon-global budget changed in the same apply must reach the
            // newly created/rebuilt program objects. Existing unchanged
            // programs are not rebuilt, so they keep their construction-time
            // budget (no retroactive resize).
            let daemon_buffer = new_config.daemon.log_buffer_bytes();

            // Apps no longer registered: stop and drop all their programs.
            // Standalone programs are kept while any standalone record still
            // defines their name (they have no app registration of their own).
            let keep: HashSet<String> = new_records.iter().map(|a| a.name.clone()).collect();
            let standalone_kept: HashSet<&str> = resolved
                .iter()
                .filter(|a| a.standalone)
                .flat_map(|a| a.programs.iter().map(|p| p.name.as_str()))
                .collect();
            let dropped: Vec<String> = st
                .programs
                .values()
                .filter(|p| match p.def.owner() {
                    Some(app) => {
                        !keep.contains(app) && !standalone_kept.contains(p.def.name.as_str())
                    }
                    None => !standalone_kept.contains(p.def.name.as_str()),
                })
                .map(|p| p.def.name.clone())
                .collect();
            for name in dropped {
                let in_scope = st
                    .programs
                    .get(&name)
                    .map(|p| scope.matches(p.def.owner().unwrap_or_default(), &p.def.name))
                    .unwrap_or(false);
                if !in_scope {
                    continue;
                }
                if let Some(mut p) = st.programs.remove(&name) {
                    info!("program[{name}] stopped (app unregistered)");
                    p.stop();
                    result.programs.push(ProgramAction {
                        app: p.def.app.clone().unwrap_or_default(),
                        program: name.clone(),
                        changed: true,
                        action: "remove".into(),
                        result: "ok".into(),
                    });
                }
            }

            // Per-app program diff.
            for app in resolved {
                let new_defs: &Vec<ResolvedProgram> = &app.programs;
                let new_names: HashSet<&str> = new_defs.iter().map(|p| p.name.as_str()).collect();
                let old_names: Vec<String> = st
                    .programs
                    .values()
                    .filter(|p| p.def.owner() == Some(app.name.as_str()))
                    .map(|p| p.def.name.clone())
                    .collect();
                for old in old_names {
                    if !new_names.contains(old.as_str()) {
                        let in_scope = st
                            .programs
                            .get(&old)
                            .map(|p| scope.matches(p.def.owner().unwrap_or_default(), &p.def.name))
                            .unwrap_or(false);
                        if !in_scope {
                            continue;
                        }
                        if let Some(mut p) = st.programs.remove(&old) {
                            info!("program[{old}] removed by apply");
                            p.stop();
                            result.programs.push(ProgramAction {
                                app: p.def.app.clone().unwrap_or_default(),
                                program: old.clone(),
                                changed: true,
                                action: "remove".into(),
                                result: "ok".into(),
                            });
                        }
                    }
                }
                for def in new_defs {
                    if !scope.matches(&app.name, &def.name) {
                        continue;
                    }
                    match st.programs.get(&def.name) {
                        Some(p) if p.def.hash == def.hash => {
                            // Unchanged definition. `--restart` restarts it
                            // unless the user stopped it; a program that
                            // crashed mid-retry (backoff) is pulled up.
                            if restart {
                                let s = p.state();
                                let user_stopped = p.user_stopped();
                                if user_stopped || s == ProgramState::Stopped {
                                    result.programs.push(ProgramAction {
                                        app: app.name.clone(),
                                        program: def.name.clone(),
                                        changed: false,
                                        action: "keep-stopped".into(),
                                        result: "ok".into(),
                                    });
                                } else {
                                    // Always stop before respawning. `spawn`
                                    // replaces `child`, so restarting a live
                                    // program would orphan the old process
                                    // (and drop its sandbox handle before the
                                    // old tree has stopped).
                                    let p = st.programs.get_mut(&def.name).unwrap();
                                    p.stop();
                                    p.spawn();
                                    result.programs.push(ProgramAction {
                                        app: app.name.clone(),
                                        program: def.name.clone(),
                                        changed: false,
                                        action: "restart".into(),
                                        result: "ok".into(),
                                    });
                                }
                            }
                            // Unchanged and no --restart: nothing happened,
                            // no entry (keeps "no changes" true).
                        }
                        Some(_) => {
                            // Changed definition: stop, rebuild; respawn only
                            // if it was alive (running/starting) or waiting
                            // out a crash backoff — never when the user
                            // stopped it.
                            let mut old = st.programs.remove(&def.name).unwrap();
                            let was_alive =
                                old.is_running() || matches!(old.state(), ProgramState::Backoff);
                            let keep_stopped = old.user_stopped() && !was_alive;
                            old.stop();
                            let budget = effective_log_buffer_bytes(def, daemon_buffer);
                            let mut np = ManagedProgram::new(def.clone(), log_dir.clone(), budget);
                            if was_alive {
                                np.spawn();
                            } else if keep_stopped {
                                // The user stopped this program; a redefinition
                                // must not resurrect it (start_eligible would
                                // otherwise autostart it again).
                                let _ = np.stop();
                            }
                            st.programs.insert(def.name.clone(), np);
                            result.programs.push(ProgramAction {
                                app: app.name.clone(),
                                program: def.name.clone(),
                                changed: true,
                                action: if was_alive {
                                    "update-and-restart".into()
                                } else {
                                    "update-only".into()
                                },
                                result: "ok".into(),
                            });
                        }
                        None => {
                            // New program: pull it up per its `restart` policy
                            // (no → only registered; unless-stopped → unless a
                            // user-stop record exists). `--restart` starts it
                            // regardless.
                            let budget = effective_log_buffer_bytes(def, daemon_buffer);
                            let mut np = ManagedProgram::new(def.clone(), log_dir.clone(), budget);
                            let started = if restart
                                || def.restart.pulls_up(st.user_stopped.contains(&def.name))
                            {
                                np.spawn();
                                true
                            } else {
                                false
                            };
                            st.programs.insert(def.name.clone(), np);
                            result.programs.push(ProgramAction {
                                app: app.name.clone(),
                                program: def.name.clone(),
                                changed: true,
                                action: if started { "start" } else { "none" }.into(),
                                result: "ok".into(),
                            });
                        }
                    }
                }
            }

            // Daemon fields that cannot hot-apply: the control endpoint is
            // bound once at startup and the listening socket is not rebindable
            // mid-flight.
            if st.config.daemon.socket != new_config.daemon.socket {
                result
                    .daemon_hints
                    .push("daemon socket changed: restart appkeeper to apply".into());
            }
            st.config = new_config.clone();
            // Persisted app records exclude staged (started-but-unpersisted)
            // apps: they were merged into the detection only so the `keep` set
            // does not drop their programs. Recording them here would leave a
            // phantom app after an abort (run-daemon-first D1).
            st.apps = new_records
                .iter()
                .filter(|a| !st.staged.contains_key(&a.name))
                .cloned()
                .collect();
        }

        // App add/remove bookkeeping for the result.
        let now_apps: HashSet<String> = new_records.iter().map(|a| a.name.clone()).collect();
        result.apps_removed = prior_apps
            .iter()
            .filter(|a| !now_apps.contains(*a))
            .cloned()
            .collect();
        result.apps_added = new_records
            .iter()
            .map(|a| a.name.clone())
            .filter(|a| !prior_apps.contains(a))
            .collect();

        // Summary line.
        let changed = result.programs.iter().filter(|p| p.changed).count();
        if result.programs.is_empty()
            && result.apps_added.is_empty()
            && result.apps_removed.is_empty()
        {
            result.summary = "no changes".into();
        } else {
            let restarted = result
                .programs
                .iter()
                .filter(|p| p.action.contains("restart") || p.action == "start")
                .count();
            result.summary =
                format!("applied: {changed} program change(s), {restarted} restart/start(s)");
        }
        self.sync_health_tasks();
        self.start_eligible();
        // Re-detect so the published pending reflects the post-apply truth
        // (a scoped apply may leave other apps still pending).
        let _ = self.detect(true);
        for e in &result.errors {
            error!("apply: {e}");
        }
        Ok(result)
    }

    // -- shutdown -----------------------------------------------------------

    /// Stop everything, highest priority first (reverse of startup order).
    pub fn shutdown_all(&self) {
        let order: Vec<String> = {
            let st = self.state.lock().unwrap();
            let mut apps = st.apps.clone();
            // Staged (started-but-unpersisted) apps are not in `st.apps` yet;
            // their programs must be stopped too, or the child would be
            // orphaned when the daemon exits (run-daemon-first D1).
            for s in st.staged.values() {
                if !apps.iter().any(|a| a.name == s.app) {
                    apps.push(AppRecord {
                        name: s.app.clone(),
                        path: s.target.clone(),
                        desc: s.resolved.desc.clone(),
                        priority: s.resolved.priority,
                    });
                }
            }
            apps.sort_by_key(|a| std::cmp::Reverse((a.priority, a.name.clone())));
            let mut order: Vec<String> = apps
                .iter()
                .flat_map(|a| {
                    let mut names: Vec<String> = st
                        .programs
                        .values()
                        .filter(|p| p.def.owner() == Some(a.name.as_str()))
                        .map(|p| p.def.name.clone())
                        .collect();
                    names.sort();
                    names
                })
                .collect();
            // Standalone programs belong to no app record; stop them too so no
            // child outlives the daemon (add-standalone-programs 1.3).
            let mut standalone: Vec<String> = st
                .programs
                .values()
                .filter(|p| p.def.is_standalone())
                .map(|p| p.def.name.clone())
                .collect();
            standalone.sort();
            order.extend(standalone);
            order
        };
        info!(
            "shutdown: stopping {} program(s) in reverse order",
            order.len()
        );
        let mut st = self.state.lock().unwrap();
        for name in order {
            if let Some(p) = st.programs.get_mut(&name) {
                p.stop();
            }
        }
    }

    // -- main loop ----------------------------------------------------------

    /// Consume commands, tick programs, until shutdown or (for `ak dev`)
    /// until every program is terminal. Runs on the supervisor thread.
    ///
    /// The loop shape is shared; the host policy decides the periodic rescan
    /// (`registry`), the tick cadence (`poll_interval`) and the return
    /// condition (`lifetime`, add-dev-webui D3). The daemon ignores the
    /// returned outcome and keeps its perpetual loop.
    pub fn run(self: &Arc<Self>) -> RunOutcome {
        let policy = self.host.policy();
        info!(
            "supervisor loop started (interval {:.1}s)",
            self.interval.as_secs_f64()
        );
        let outcome = loop {
            while let Some(cmd) = self.pop_command() {
                self.execute(cmd);
            }
            if self.state.lock().unwrap().shutdown.load(Ordering::SeqCst) {
                break RunOutcome::Shutdown;
            }
            // Periodic detection: disk edits become pending without any
            // manual `reload`. The mtime+size fast path keeps this cheap.
            // A dev instance has no registry to scan.
            if policy.registry == RegistryWatch::Scan
                && let Err(e) = self.detect(false)
            {
                warn!("periodic detection skipped: {e:#}");
            }
            {
                let mut st = self.state.lock().unwrap();
                let now = Instant::now();
                for p in st.programs.values_mut() {
                    p.tick(now);
                }
            }
            // Release sandbox cgroups whose process trees have fully exited
            // since the owning run ended. Bounded and non-blocking; nothing is
            // killed. Runs outside the state lock.
            #[cfg(target_os = "linux")]
            crate::sandbox::reap_retired();
            // Re-evaluate dependencies each pass: a dependency that reached
            // running (or became permanently unavailable) unblocks (or
            // fatalizes) waiting programs.
            self.start_eligible();
            // `ak dev` lifetime: any fatal ends the run (the rest are stopped
            // below); every program `exited`/`fatal` ends it naturally. A
            // console `stop` (`Stopped`) is deliberately not terminal.
            if policy.lifetime == Lifetime::UntilAllTerminal {
                let terminal =
                    {
                        let st = self.state.lock().unwrap();
                        if st
                            .programs
                            .values()
                            .any(|p| p.state() == ProgramState::Fatal)
                        {
                            Some(RunOutcome::Fatal)
                        } else if st.programs.values().all(|p| {
                            matches!(p.state(), ProgramState::Exited | ProgramState::Fatal)
                        }) {
                            Some(RunOutcome::AllTerminal)
                        } else {
                            None
                        }
                    };
                if let Some(verdict) = terminal {
                    break verdict;
                }
            }
            // Sleep in slices so commands and shutdown wake us promptly.
            let deadline = Instant::now() + self.interval;
            while Instant::now() < deadline {
                if self.state.lock().unwrap().shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let guard = self.queue.lock().unwrap();
                let remaining = deadline.saturating_duration_since(Instant::now());
                let slice = remaining.min(Duration::from_millis(100));
                let (guard, _) = self.cv.wait_timeout(guard, slice).unwrap();
                let pending = !guard.is_empty();
                drop(guard);
                if pending {
                    break;
                }
            }
        };
        info!("shutdown requested, stopping all programs...");
        match outcome {
            // Both terminal exits stop the rest in the host's order: the
            // daemon keeps its priority-reverse `shutdown_all`; `ak dev`
            // stops in reverse of the order the programs were started.
            RunOutcome::Shutdown | RunOutcome::Fatal => match policy.stop_order {
                StopOrder::PriorityReverse => self.shutdown_all(),
                StopOrder::StartOrderReverse => self.stop_start_order_reverse(),
            },
            // Everything already reached a terminal state: nothing to stop.
            RunOutcome::AllTerminal => {}
        }
        // Last chance for leaves retired during shutdown; still non-blocking.
        #[cfg(target_os = "linux")]
        crate::sandbox::reap_retired();
        // Leaves are gone; release the appkeeper-owned branch too. A branch
        // that still has leaves (another daemon's runs) is kept, and a daemon
        // that needs it again re-creates it before its next leaf.
        #[cfg(target_os = "linux")]
        crate::sandbox::cleanup_branch();
        // Log archives are compressed off the pump threads; apply whatever is
        // still queued before exiting so a graceful stop does not leave `.tmp`
        // files behind (log-management spec: 不丢失已写入内容). Bounded — a
        // stuck worker must not delay the daemon's exit indefinitely.
        if !pump::flush_rotations(Duration::from_secs(10)) {
            warn!("log compression backlog did not drain before exit; archives may remain as .tmp");
        }
        info!("all programs stopped, appkeeper exits");
        outcome
    }

    /// Stop this session's programs in reverse spawn order (`ak dev`,
    /// add-dev-webui D3). Terminal programs and console-stopped ones are
    /// skipped; a program in backoff has its pending restart cancelled by
    /// `stop`. A live program missing from `start_order` (cannot normally
    /// happen) is still stopped so no child outlives the run.
    fn stop_start_order_reverse(&self) {
        let mut st = self.state.lock().unwrap();
        let order: Vec<String> = st.start_order.iter().rev().cloned().collect();
        for name in &order {
            if let Some(p) = st.programs.get_mut(name)
                && !matches!(
                    p.state(),
                    ProgramState::Stopped | ProgramState::Exited | ProgramState::Fatal
                )
            {
                p.stop();
            }
        }
        let known: HashSet<String> = st.start_order.iter().cloned().collect();
        for (name, p) in st.programs.iter_mut() {
            if !known.contains(name)
                && !matches!(
                    p.state(),
                    ProgramState::Stopped | ProgramState::Exited | ProgramState::Fatal
                )
            {
                p.stop();
            }
        }
    }
}

// -- shared health checker (add-dev-webui D3) --------------------------------

/// Spawn the health-checker thread shared by both hosts: it probes the tasks
/// published in `sup.health_tasks` and feeds each result back through
/// `record_health`, enqueueing `Command::HealthRestart` when a
/// `restart_on_unhealthy` trip is requested. The daemon entry point and (later)
/// `ak dev` call this same helper, so the restart path cannot drift.
pub fn spawn_health_checker(sup: Arc<Supervisor>) -> Result<()> {
    let tasks = sup.health_tasks.clone();
    std::thread::Builder::new()
        .name("health-checker".into())
        .spawn(move || {
            health::checker_loop(tasks, move |name, ok| {
                let restart = {
                    let mut st = sup.state.lock().unwrap();
                    st.programs
                        .get_mut(&name)
                        .map(|p| p.record_health(ok, std::time::Instant::now()))
                        .unwrap_or(false)
                };
                if restart {
                    sup.enqueue(Command::HealthRestart { name });
                }
            });
        })
        .context("failed to spawn health checker")?;
    Ok(())
}

// -- Web console lifecycle (config-driven-webui) ----------------------------

/// How long `reload` waits for the webui manager to converge on a new intent.
const WEBUI_CONVERGE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the manager waits for a running console to stop before detaching
/// it (the detached thread ends on its own; its port may linger briefly).
const WEBUI_STOP_WAIT: Duration = Duration::from_secs(3);
/// Manager poll slice: reaps dead instances while idle between intents.
const WEBUI_MANAGER_POLL: Duration = Duration::from_millis(500);
/// How long `start_webui` waits for the bind report before assuming success.
const WEBUI_BIND_WAIT: Duration = Duration::from_secs(5);

/// The desired web-console state, derived from the `[webui]` config section:
/// present = enabled at `listen`, absent = disabled (design D1: presence IS
/// the switch, there is no boolean).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebuiIntent {
    pub enabled: bool,
    pub listen: String,
    /// How the token is sourced: `Auto` (generated, design D4) or a fixed
    /// config value. Serialized nowhere — `/v1/webui` reports only the mode
    /// name (`auth`).
    pub mode: WebuiTokenMode,
    /// The resolved token the console must enforce. For `Auto` this is the
    /// generated token; empty only when generation failed, in which case the
    /// manager refuses to serve (never an empty credential).
    pub token: String,
}

impl WebuiIntent {
    pub fn disabled() -> Self {
        Self::default()
    }

    /// Resolve the config's console intent into a runnable one (design D4).
    /// `previous` is the currently published intent: it is consulted only to
    /// keep an `auto` token alive across reloads (auto → auto with an
    /// unchanged `listen`), so a routine `ak config --reload` does not kick
    /// every browser session. Generation failure is logged here and yields an
    /// empty token; the manager degrades (records the error, does not serve)
    /// exactly like a bind failure.
    pub fn from_config(config: &DaemonConfig, previous: Option<&WebuiIntent>) -> Self {
        let Some(listen) = config.webui_listen() else {
            return Self::disabled();
        };
        let mode = config.webui_token_mode().unwrap_or_default();
        let token = match &mode {
            WebuiTokenMode::Fixed(token) => token.clone(),
            WebuiTokenMode::Auto => {
                let keep = previous.filter(|p| {
                    p.enabled
                        && p.listen == listen
                        && p.mode == WebuiTokenMode::Auto
                        && !p.token.is_empty()
                });
                match keep {
                    Some(p) => p.token.clone(),
                    None => match crate::web::generate_console_token() {
                        Ok(token) => token,
                        Err(e) => {
                            error!(
                                "webui console token generation failed: {e}; \
                                 the console will not be served"
                            );
                            String::new()
                        }
                    },
                }
            }
        };
        Self {
            enabled: true,
            listen: listen.to_string(),
            mode,
            token,
        }
    }

    /// Does an instance bound to `listen` with this token already satisfy the
    /// intent? Rotating the token forces a rebind — the router holds it.
    fn serves(&self, listen: &str, auth_token: &str) -> bool {
        self.enabled && self.listen == listen && self.token == auth_token
    }
}

/// Read-only view of the console lifecycle for `GET /v1/webui` (design D10):
/// the published intent plus the manager's last convergence outcome. The
/// token is deliberately *not* part of a serde structure; the endpoint reads
/// the live token from [`crate::web::ConsoleAuth`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebuiSnapshot {
    pub intent: WebuiIntent,
    /// True only when the manager applied the current intent with a running
    /// console (a disabled intent is never "serving").
    pub serving: bool,
    /// The manager's last failure note, if any (`None` on success or before
    /// the first convergence).
    pub error: Option<String>,
}

/// Shared intent mailbox between the reload path (writer) and the resident
/// manager thread (reader/converger). Plain Mutex + Condvar on purpose: the
/// manager must be usable before any tokio runtime exists and must never be
/// tied to one (design D3). A generation counter makes the handshake
/// race-free: `set_desired` bumps it and `wait_applied` waits until the
/// manager reports exactly that generation.
#[derive(Default)]
struct WebuiShared {
    /// `None` = disabled intent at generation 0.
    desired: Option<(WebuiIntent, u64)>,
    /// Latest `(generation, ok, note)` reported by the manager.
    applied: Option<(u64, bool, String)>,
}

/// Handle for publishing the console intent and waiting for convergence.
/// Lives on `Supervisor` so the API threads (reload) and main.rs (startup)
/// share one instance with the manager thread.
pub struct WebuiControl {
    shared: Mutex<WebuiShared>,
    cv: Condvar,
}

impl WebuiControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            shared: Mutex::new(WebuiShared::default()),
            cv: Condvar::new(),
        })
    }

    /// Publish a new intent and return its generation (reload/startup path).
    pub fn set_desired(&self, intent: WebuiIntent) -> u64 {
        let mut sh = self.shared.lock().unwrap();
        let generation = sh.desired.as_ref().map(|(_, g)| *g).unwrap_or(0) + 1;
        sh.desired = Some((intent, generation));
        sh.applied = None;
        self.cv.notify_all();
        generation
    }

    /// Current intent + generation (manager thread).
    fn desired(&self) -> (WebuiIntent, u64) {
        let sh = self.shared.lock().unwrap();
        sh.desired.clone().unwrap_or((WebuiIntent::disabled(), 0))
    }

    /// The console's published intent and last applied outcome. `GET /v1/webui`
    /// reports this verbatim (design D10): `enabled` is the intent, `serving`
    /// is only true when that intent was applied with a live console, and an
    /// unapplied/failed convergence carries the note in `error`.
    pub fn snapshot(&self) -> WebuiSnapshot {
        let sh = self.shared.lock().unwrap();
        let (desired_generation, intent) = match &sh.desired {
            Some((intent, generation)) => (*generation, intent.clone()),
            None => (0, WebuiIntent::disabled()),
        };
        // Only the generation the manager actually converged on counts. A
        // mismatch is the reload window (new intent published, manager still
        // holding the old console) or a late result from the previous
        // generation; reporting `serving` there would let `/v1/webui` echo a
        // token the current intent no longer owns.
        let (serving, error) = match &sh.applied {
            Some((generation, true, _)) if *generation == desired_generation => {
                (intent.enabled, None)
            }
            Some((generation, false, note)) if *generation == desired_generation => {
                (false, Some(note.clone()))
            }
            _ => (false, None),
        };
        WebuiSnapshot {
            intent,
            serving,
            error,
        }
    }

    /// Bounded wait until the manager reports `generation` applied. On timeout the
    /// console may still converge later; the caller surfaces the note.
    pub fn wait_applied(&self, generation: u64, timeout: Duration) -> (bool, String) {
        let mut sh = self.shared.lock().unwrap();
        let deadline = Instant::now() + timeout;
        loop {
            if let Some((g, ok, note)) = &sh.applied
                && *g >= generation
            {
                return (*ok, note.clone());
            }
            let now = Instant::now();
            if now >= deadline {
                return (
                    false,
                    "webui change did not converge in time (the manager retries on the next reload)"
                        .to_string(),
                );
            }
            let (guard, _) = self
                .cv
                .wait_timeout(sh, deadline.saturating_duration_since(now))
                .unwrap();
            sh = guard;
        }
    }

    /// Manager thread: record the outcome for generation `generation`.
    fn mark_applied(&self, generation: u64, ok: bool, note: String) {
        let mut sh = self.shared.lock().unwrap();
        sh.applied = Some((generation, ok, note));
        self.cv.notify_all();
    }

    /// Manager thread: bounded wait for a newer intent. Wakes early on
    /// `set_desired` (it notifies the condvar); daemon shutdown is noticed
    /// by the loop's own poll at the latest.
    fn wait_for_change(&self, seen: u64, timeout: Duration) {
        let guard = self.shared.lock().unwrap();
        let current = guard.desired.as_ref().map(|(_, g)| *g).unwrap_or(0);
        if current > seen {
            return;
        }
        let _ = self.cv.wait_timeout(guard, timeout).unwrap();
    }
}

/// One live console instance owned by the manager thread.
struct RunningWebui {
    listen: String,
    /// The token the running router enforces; part of the identity, so a
    /// rotated token rebinds instead of leaving the old one in place.
    token: String,
    stop: Arc<crate::web::WebuiLifecycle>,
    handle: Option<std::thread::JoinHandle<Result<()>>>,
}

impl RunningWebui {
    /// If the serve thread already exited (unexpected crash), take and join
    /// it. Returns true when an instance was reaped.
    fn reap_if_finished(&mut self) -> bool {
        let done = self
            .handle
            .as_ref()
            .map(|h| h.is_finished())
            .unwrap_or(true);
        if done {
            if let Some(h) = self.handle.take()
                && let Err(e) = h.join()
            {
                error!("webui console thread panicked: {e:?}");
            }
            return true;
        }
        false
    }

    /// Ask the instance to stop and wait (bounded) for its thread. Returns
    /// false when it did not stop in time — the thread is detached and its
    /// port may stay bound a little longer; a same-port restart then fails
    /// the bind, which the manager reports non-fatally (design D5).
    fn stop_and_wait(&mut self) -> bool {
        self.stop.stop();
        let deadline = Instant::now() + WEBUI_STOP_WAIT;
        while Instant::now() < deadline {
            if self
                .handle
                .as_ref()
                .map(|h| h.is_finished())
                .unwrap_or(true)
            {
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        warn!(
            "webui console on {} did not stop within {:?}; detaching it",
            self.listen, WEBUI_STOP_WAIT
        );
        self.handle = None;
        false
    }
}

/// Spawn one console instance and report `(instance, ok, note)`. Bind
/// failures are non-fatal (design D5): the daemon keeps running without the
/// console and the note explains how to retry.
fn start_webui(
    sup: &Arc<Supervisor>,
    listen: &str,
    auth_token: &str,
) -> (Option<RunningWebui>, bool, String) {
    debug_assert!(
        !auth_token.is_empty(),
        "the manager never starts a console without a token"
    );
    let stop = crate::web::WebuiLifecycle::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let sup2 = Arc::clone(sup);
    let stop2 = Arc::clone(&stop);
    let addr = listen.to_string();
    let token = auth_token.to_string();
    let handle = std::thread::Builder::new()
        .name("webui".into())
        .spawn(move || crate::web::serve(sup2, &addr, &token, stop2, Some(tx)))
        .expect("spawn webui thread");
    match rx.recv_timeout(WEBUI_BIND_WAIT) {
        Ok(Ok(bound)) => (
            Some(RunningWebui {
                listen: bound.clone(),
                token: auth_token.to_string(),
                stop,
                handle: Some(handle),
            }),
            true,
            format!("webui console serving on http://{bound}"),
        ),
        Ok(Err(e)) => {
            let _ = handle.join();
            (
                None,
                false,
                format!(
                    "webui console unavailable: {e:#} (daemon continues without it; fix the config and reload to retry)"
                ),
            )
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => (
            None,
            false,
            "webui console exited during startup".to_string(),
        ),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // Slow bind (rare): assume it is coming; the manager reaps the
            // instance if the thread dies.
            (
                Some(RunningWebui {
                    listen: listen.to_string(),
                    token: auth_token.to_string(),
                    stop,
                    handle: Some(handle),
                }),
                true,
                format!("webui console binding on {listen}"),
            )
        }
    }
}

/// Resident manager: converges the running console to the latest intent.
/// Runs on its own thread for the daemon's lifetime; on daemon shutdown it
/// stops the console first so the port is released promptly.
pub fn webui_manager_loop(sup: Arc<Supervisor>) {
    let mut running: Option<RunningWebui> = None;
    let mut converged_gen: u64 = 0;
    loop {
        if sup.state.lock().unwrap().shutdown.load(Ordering::SeqCst) {
            if let Some(r) = running.as_mut() {
                r.stop_and_wait();
            }
            return;
        }
        // Reap crashed instances. No auto-restart (design D5): the console
        // comes back on the next intent change (i.e. an explicit reload).
        let reaped = running
            .as_mut()
            .map(|r| (r.reap_if_finished(), r.listen.clone()))
            .filter(|(done, _)| *done)
            .map(|(_, listen)| listen);
        if let Some(listen) = reaped {
            error!(
                "webui console on {listen} exited unexpectedly; daemon continues without it (reload to retry)"
            );
            running = None;
        }
        let (desired, generation) = sup.webui.desired();
        if generation > converged_gen {
            let matches = running
                .as_ref()
                .map(|r| desired.serves(&r.listen, &r.token))
                .unwrap_or(false);
            if matches {
                sup.webui.mark_applied(
                    generation,
                    true,
                    format!("webui console serving on http://{}", desired.listen),
                );
            } else {
                if let Some(old) = running.as_mut() {
                    old.stop_and_wait();
                }
                running = None;
                if desired.enabled && desired.token.is_empty() {
                    // Auto-token generation failed (design D3/D4): degrade
                    // exactly like a bind failure instead of serving an
                    // empty credential.
                    let note = "webui console unavailable: no secure random source for the \
                                auto token (daemon continues without it; fix the environment \
                                and reload to retry)"
                        .to_string();
                    error!("{note}");
                    sup.webui.mark_applied(generation, false, note);
                } else if desired.enabled {
                    info!("webui console starting on {}", desired.listen);
                    let (inst, ok, note) = start_webui(&sup, &desired.listen, &desired.token);
                    running = inst;
                    // Log degraded starts (bind failure, early exit) right
                    // here so both `run` startup and `reload` record it —
                    // the note alone is only visible to reload's reply.
                    if !ok {
                        error!("{note}");
                    }
                    sup.webui.mark_applied(generation, ok, note);
                } else {
                    info!("webui console disabled");
                    sup.webui
                        .mark_applied(generation, true, "webui console disabled".to_string());
                }
            }
            converged_gen = generation;
        }
        sup.webui.wait_for_change(generation, WEBUI_MANAGER_POLL);
    }
}

/// mtime+size of a config file, or None when it cannot be stat'ed.
fn file_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn answer(reply: Option<Reply>, r: Result<String>) {
    if let Some(tx) = reply {
        let _ = tx.send(r);
    }
}

/// The refusal a same-name `ak run` gets without `--force`
/// (refuse-run-existing-app D3/D8): names the colliding program and points at
/// the two escapes (a different `--name`, or an explicit overwrite).
fn adhoc_conflict_message(name: &str) -> String {
    format!(
        "program {name:?} is already registered — `ak run` refuses to replace an existing \
         program or app; choose another `--name`, or pass `--force` to overwrite the run \
         record"
    )
}

/// True when a record's text carries one of this tool's scaffold headers:
/// the current run header or the legacy compose header (older run products
/// were rendered by the compose scaffold). A hand-written file has neither.
fn is_generated_record(text: &str) -> bool {
    let first = text.lines().next().unwrap_or_default();
    first.starts_with("# Registered by `ak run`") || first.starts_with("# Composed by `ak compose")
}

// -- startup judgement (run-daemon-first D3/D5) ------------------------------

/// Poll interval for the startup judgement. Runs on the HTTP connection
/// thread (never the supervision loop), so a sleep here blocks nothing.
pub const STARTUP_POLL: Duration = Duration::from_millis(50);

/// Outcome of waiting for a staged program to be judged started.
#[derive(Debug, Clone, PartialEq)]
pub enum StartupOutcome {
    /// `Running` and (if a health check exists) its first probe passed.
    Started { pid: Option<u32> },
    /// A terminal failure: the program died before `startsecs`, entered
    /// `fatal`, or was stopped. `phase` names the failed stage.
    Failed { phase: &'static str, reason: String },
    /// The estimate elapsed without a verdict.
    TimedOut { waited_secs: f64 },
}

/// Wait for the startup judgement of `program` (run-daemon-first D3): poll
/// its state until `Running && health_confirmed`, a terminal failure, or the
/// `estimate` budget elapses. Called by the HTTP connection thread — it never
/// touches the command queue and never blocks the supervision loop.
pub fn wait_startup(sup: &Supervisor, program: &str, estimate: Duration) -> StartupOutcome {
    wait_startup_with(sup, program, estimate, STARTUP_POLL)
}

/// Body of [`wait_startup`] with an injectable poll interval (tests).
fn wait_startup_with(
    sup: &Supervisor,
    program: &str,
    estimate: Duration,
    poll: Duration,
) -> StartupOutcome {
    let start = Instant::now();
    let deadline = start + estimate;
    loop {
        {
            let st = sup.state.lock().unwrap();
            if let Some(outcome) = poll_startup(&st, program) {
                return outcome;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return StartupOutcome::TimedOut {
                waited_secs: now.duration_since(start).as_secs_f64(),
            };
        }
        std::thread::sleep(poll.min(deadline.saturating_duration_since(now)));
    }
}

/// One poll of `program`'s startup judgement: `None` while still in flight
/// (`Running`/`Starting`/`Stopping` without a confirmed health check), the
/// verdict otherwise. Shared by [`wait_startup`] (single program) and the
/// compose-up multi-program wait (add-compose-up D4).
fn poll_startup(st: &SupervisorState, program: &str) -> Option<StartupOutcome> {
    match st.programs.get(program) {
        None => Some(StartupOutcome::Failed {
            phase: "startup",
            reason: format!("program {program:?} disappeared before it started"),
        }),
        Some(p) => match p.state() {
            ProgramState::Running if p.health_confirmed() => {
                Some(StartupOutcome::Started { pid: p.pid() })
            }
            ProgramState::Running | ProgramState::Starting | ProgramState::Stopping => None,
            ProgramState::Fatal => Some(StartupOutcome::Failed {
                phase: "startup",
                reason: p
                    .fatal_reason()
                    .map(String::from)
                    .unwrap_or_else(|| "program entered the fatal state".into()),
            }),
            ProgramState::Exited => Some(StartupOutcome::Failed {
                phase: "startup",
                reason: p
                    .last_exit()
                    .map(|e| format!("program exited before startsecs: {e}"))
                    .unwrap_or_else(|| "program exited before startsecs".into()),
            }),
            ProgramState::Backoff => {
                // The start failed and a retry is scheduled: the first
                // failed start IS the failure (process-management spec:
                // 稳定运行前退出计入启动失败).
                Some(StartupOutcome::Failed {
                    phase: "startup",
                    reason: p
                        .last_exit()
                        .map(|e| format!("program exited before startsecs: {e}"))
                        .unwrap_or_else(|| "program exited before startsecs".into()),
                })
            }
            ProgramState::Stopped => Some(StartupOutcome::Failed {
                phase: "startup",
                reason: "program was stopped before it started".into(),
            }),
        },
    }
}

/// Effective in-memory log buffer budget for one program: the declared
/// `log.buffer_size` (already merged/parsed into the resolved definition)
/// wins; otherwise the daemon global `daemon.log_buffer_size` bytes. Fixed
/// when the `ManagedProgram` is constructed (a reload does not resize it).
fn effective_log_buffer_bytes(def: &ResolvedProgram, daemon_default: u64) -> u64 {
    def.log_buffer_bytes.unwrap_or(daemon_default)
}

/// Per-program upper bound of the startup judgement (the app-level max lives
/// in [`Supervisor::startup_estimate_secs`]): `startsecs` without a health
/// check; otherwise `startsecs + start_period + interval × retries`.
fn program_estimate_secs(p: &ResolvedProgram) -> f64 {
    match &p.health {
        None => p.startsecs,
        Some(h) => p.startsecs + h.start_period + h.interval * f64::from(h.retries),
    }
}

/// Parallel waiter for the compose-up pipeline's startup judgements
/// (add-compose-up D4): every program is polled against its OWN deadline, so
/// the total wall time is ≈ max(estimate) instead of Σ. The caller drives it
/// from the HTTP connection thread and streams one frame per settled program.
pub struct ComposeWaitTracker {
    /// (program, deadline) still in flight.
    pending: Vec<(String, Instant)>,
    start: Instant,
}

impl ComposeWaitTracker {
    /// Deadlines are the per-program estimates plus a slack margin (the same
    /// margin the single-program wait uses).
    pub fn new(waits: &[ComposeWait]) -> Self {
        let now = Instant::now();
        Self {
            pending: waits
                .iter()
                .map(|w| {
                    (
                        w.program.clone(),
                        now + Duration::from_secs_f64(w.estimate_secs.max(0.1) + 5.0),
                    )
                })
                .collect(),
            start: now,
        }
    }

    pub fn finished(&self) -> bool {
        self.pending.is_empty()
    }

    /// One poll pass: settle every program whose verdict (or own deadline) has
    /// arrived and return the newly settled outcomes in wait order. Programs
    /// still in flight stay pending.
    pub fn poll(&mut self, sup: &Supervisor) -> Vec<(String, StartupOutcome)> {
        let mut settled = Vec::new();
        let now = Instant::now();
        self.pending.retain(|(program, deadline)| {
            let verdict = {
                let st = sup.state.lock().unwrap();
                poll_startup(&st, program)
            };
            let Some(verdict) = verdict else {
                if now >= *deadline {
                    settled.push((
                        program.clone(),
                        StartupOutcome::TimedOut {
                            waited_secs: now.duration_since(self.start).as_secs_f64(),
                        },
                    ));
                    return false;
                }
                return true; // still in flight
            };
            settled.push((program.clone(), verdict));
            false
        });
        settled
    }
}

/// Dependency order over a declaration's programs — dependencies first, name
/// tie-break (the same effective ordering the app fan-out uses). Dependencies
/// on programs outside the declaration don't constrain the order (they are
/// validated against the live registry, and a failed dependency fails the
/// round anyway). Deterministic: the ready set is always name-sorted.
fn declaration_order(programs: &[ResolvedProgram]) -> Vec<String> {
    let mut remaining: std::collections::BTreeMap<String, &ResolvedProgram> =
        programs.iter().map(|p| (p.name.clone(), p)).collect();
    let mut emitted = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let ready: Vec<String> = remaining
            .values()
            .filter(|p| p.depends_on.iter().all(|d| !remaining.contains_key(d)))
            .map(|p| p.name.clone())
            .collect();
        if ready.is_empty() {
            // A cycle cannot reach this point (validate_all rejects one), but
            // degrade to sorted order instead of looping forever.
            emitted.extend(remaining.into_keys());
            break;
        }
        for n in ready {
            remaining.remove(&n);
            emitted.push(n);
        }
    }
    emitted
}

/// A compact difference summary between the record on disk and the rendered
/// snapshot (add-compose-up D3 "附差异摘要"): `[app]`-level note plus one line
/// per added/removed/changed program. The granularity is presentational and
/// does not affect the endpoint contract.
fn diff_summary(old: Option<&str>, new: &str) -> Vec<String> {
    let parse = |t: &str| -> Option<toml::Table> { t.parse().ok() };
    let Some(old_t) = old.and_then(parse) else {
        return vec![match old {
            Some(_) => "existing record is unreadable and will be replaced".into(),
            None => "no existing record content".into(),
        }];
    };
    let Some(new_t) = parse(new) else {
        return vec!["rendered snapshot is not a TOML table".into()];
    };
    let mut out = Vec::new();
    if old_t.get("app") != new_t.get("app") {
        out.push("[app] defaults differ".into());
    }
    let empty = toml::Table::new();
    let oldp = old_t
        .get("program")
        .and_then(|v| v.as_table())
        .unwrap_or(&empty);
    let newp = new_t
        .get("program")
        .and_then(|v| v.as_table())
        .unwrap_or(&empty);
    for (pname, nv) in newp {
        match oldp.get(pname) {
            None => out.push(format!("program {pname:?} added")),
            Some(ov) if ov != nv => out.push(format!("program {pname:?} changed")),
            Some(_) => {}
        }
    }
    for pname in oldp.keys() {
        if !newp.contains_key(pname) {
            out.push(format!("program {pname:?} removed"));
        }
    }
    if out.is_empty() {
        out.push("file bytes differ".into());
    }
    out
}

// -- human-readable rendering ---------------------------------------------

/// Render a pending preview: what would change if `apply` ran now.
pub fn render_pending(doc: &PendingDoc) -> String {
    if doc.is_empty() {
        return "no pending changes".into();
    }
    let mut out = Vec::new();
    if !doc.programs.is_empty() {
        out.push(format!("pending changes ({}):", doc.programs.len()));
        for p in &doc.programs {
            let state = if p.running { "running" } else { "stopped" };
            out.push(format!(
                "  {}.{} [{state}] config changed",
                p.app, p.program
            ));
        }
    }
    for a in &doc.apps_added {
        out.push(format!("  app[{a}] registered (new)"));
    }
    for a in &doc.apps_removed {
        out.push(format!("  app[{a}] unregistered"));
    }
    for h in &doc.daemon_hints {
        out.push(format!("  {h}"));
    }
    for e in &doc.errors {
        out.push(format!("  {e}"));
    }
    out.push("run `ak apply` to apply".into());
    out.join("\n")
}

/// Render an apply result as three plain groups: applied changes, restarts,
/// untouched — one line per program so what happened is obvious at a glance.
pub fn render_apply(r: &ApplyResult) -> String {
    let mut out = Vec::new();
    let applied: Vec<&ProgramAction> = r
        .programs
        .iter()
        .filter(|p| p.changed && p.action != "remove")
        .collect();
    let restarted: Vec<&ProgramAction> = r
        .programs
        .iter()
        .filter(|p| !p.changed && p.action.contains("restart"))
        .collect();
    let untouched: Vec<&ProgramAction> = r
        .programs
        .iter()
        .filter(|p| p.action == "none" || p.action == "keep-stopped")
        .collect();
    let removed: Vec<&ProgramAction> = r.programs.iter().filter(|p| p.action == "remove").collect();

    if r.programs.is_empty() && r.apps_added.is_empty() && r.apps_removed.is_empty() {
        out.push("no changes".into());
    }
    if !applied.is_empty() {
        out.push("changed:".into());
        for p in applied {
            out.push(format!("  {}.{} -> {}", p.app, p.program, p.action));
        }
    }
    if !restarted.is_empty() {
        out.push("restarted (--restart):".into());
        for p in restarted {
            out.push(format!("  {}.{}", p.app, p.program));
        }
    }
    if !removed.is_empty() {
        out.push("removed:".into());
        for p in removed {
            out.push(format!("  {}.{}", p.app, p.program));
        }
    }
    if !untouched.is_empty() {
        out.push("untouched:".into());
        for p in untouched {
            out.push(format!("  {}.{} ({})", p.app, p.program, p.action));
        }
    }
    for a in &r.apps_added {
        out.push(format!("app[{a}] added"));
    }
    for a in &r.apps_removed {
        out.push(format!("app[{a}] removed"));
    }
    for h in &r.daemon_hints {
        out.push(h.clone());
    }
    for e in &r.errors {
        out.push(e.clone());
    }
    out.push(r.summary.clone());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write an app config, register it (link), build a supervisor with it
    /// loaded — the harness for detect/apply tests.
    fn unique_tag() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        SEQ.fetch_add(1, Ordering::Relaxed) ^ ((std::process::id() as u64) << 32)
    }

    /// Register `target` as `app_dir/<name>.toml` for tests, mirroring
    /// `registry::make_link` (symlink; hard-link fallback where symlinks
    /// need privileges, e.g. unprivileged Windows).
    fn link_for_test(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(target, link).is_err() {
                std::fs::hard_link(target, link).unwrap();
            }
        }
    }

    fn setup(app_name: &str, toml_text: &str) -> (Arc<Supervisor>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ak-test-apply-{}-{}", unique_tag(), app_name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        // Pin log_dir and state_dir per test: the built-in defaults are
        // shared (/tmp/appkeeper/logs, the home state dir), where the
        // persisted user-stop record (state.json) would leak across
        // concurrently running tests.
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let app_file = dir.join(config::DECLARATION_FILE);
        std::fs::write(&app_file, toml_text).unwrap();
        link_for_test(
            &app_file,
            &dir.join("app.d").join(format!("{app_name}.toml")),
        );

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        (sup, app_file)
    }

    /// Poll until `name` reaches `want`, ticking the program like the
    /// supervision loop would (tests have no run loop).
    fn wait_state(sup: &Supervisor, name: &str, want: ProgramState) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let mut st = sup.state.lock().unwrap();
            if let Some(p) = st.programs.get_mut(name) {
                p.tick(Instant::now());
                if p.state() == want {
                    return;
                }
            }
            drop(st);
            std::thread::sleep(Duration::from_millis(20));
        }
        let st = sup.state.lock().unwrap();
        let got = st
            .programs
            .get(name)
            .map(|p| p.state())
            .unwrap_or(ProgramState::Fatal);
        panic!("program {name} never reached {want:?}, got {got:?}");
    }

    /// Multi-app harness: one temp root with `app.d`, each app linked into it.
    /// Returns the supervisor plus `(name -> deployment config file)`.
    fn setup_apps(
        tag: &str,
        apps: &[(&str, &str)],
    ) -> (
        Arc<Supervisor>,
        PathBuf,
        std::collections::HashMap<String, PathBuf>,
    ) {
        let dir = std::env::temp_dir().join(format!("ak-test-apps-{tag}-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let mut files = std::collections::HashMap::new();
        for (name, toml_text) in apps {
            let f = dir.join(format!("{name}-appkeeper.toml"));
            std::fs::write(&f, toml_text).unwrap();
            link_for_test(&f, &dir.join("app.d").join(format!("{name}.toml")));
            files.insert(name.to_string(), f);
        }
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        (sup, dir, files)
    }

    /// configuration: reload only detects — a modified file shows up in the
    /// pending preview while the program's state and pid are untouched.
    #[test]
    fn reload_detects_without_touching_programs() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        let mgr = spawn_manager(&sup);
        wait_state(&sup, "p", ProgramState::Running);
        let pid_before = sup.state.lock().unwrap().programs["p"].pid();

        std::fs::write(
            &app_file,
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 60'\nstartsecs = 0.0\n",
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains("p"),
            "preview lists the changed program: {out}"
        );
        assert!(
            out.contains("webui: webui console disabled"),
            "reload always reports the webui outcome: {out}"
        );

        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["p"].pid(), pid_before, "no restart on reload");
            let cmdline = format!(
                "{} {}",
                st.programs["p"].def.command,
                st.programs["p"].def.args.join(" ")
            );
            assert_eq!(cmdline, "sleep 30", "old definition still running");
            assert_eq!(st.pending.programs.len(), 1);
            assert!(st.pending.programs[0].running);
        }
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: apply with nothing pending is a no-op.
    #[test]
    fn apply_with_no_changes_is_idempotent() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("no changes"), "{out}");
        {
            let st = sup.state.lock().unwrap();
            assert!(st.pending.is_empty());
        }
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: a changed running program stops, rebuilds, restarts.
    #[test]
    fn apply_updates_and_restarts_running_program() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "p", ProgramState::Running);
        std::fs::write(
            &app_file,
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 60'\nstartsecs = 0.0\n",
        )
        .unwrap();

        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("update-and-restart"), "{out}");
        wait_state(&sup, "p", ProgramState::Running);
        {
            let st = sup.state.lock().unwrap();
            let cmdline = format!(
                "{} {}",
                st.programs["p"].def.command,
                st.programs["p"].def.args.join(" ")
            );
            assert_eq!(cmdline, "sleep 60");
            assert!(st.pending.is_empty(), "pending cleared after full apply");
        }
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: a changed but user-stopped program is redefined and
    /// stays stopped.
    #[test]
    fn apply_redefines_but_keeps_user_stopped() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "p", ProgramState::Running);
        {
            let mut st = sup.state.lock().unwrap();
            st.programs.get_mut("p").unwrap().stop();
        }
        wait_state(&sup, "p", ProgramState::Stopped);
        std::fs::write(
            &app_file,
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 60'\nstartsecs = 0.0\n",
        )
        .unwrap();

        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("update-only"), "{out}");
        {
            let st = sup.state.lock().unwrap();
            let cmdline = format!(
                "{} {}",
                st.programs["p"].def.command,
                st.programs["p"].def.args.join(" ")
            );
            assert_eq!(cmdline, "sleep 60", "definition replaced");
            assert_eq!(st.programs["p"].state(), ProgramState::Stopped);
            assert!(st.programs["p"].pid().is_none());
        }
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: --restart restarts an unchanged running program but
    /// never pulls up one the user stopped.
    #[test]
    fn apply_restart_flag_respects_user_stops() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = true\n[program.up]\ncommand = 'sleep 30'\nstartsecs = 0.0\n\
             [program.down]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "up", ProgramState::Running);
        wait_state(&sup, "down", ProgramState::Running);
        let pid_up_before = sup.state.lock().unwrap().programs["up"].pid();
        {
            let mut st = sup.state.lock().unwrap();
            st.programs.get_mut("down").unwrap().stop();
        }
        wait_state(&sup, "down", ProgramState::Stopped);

        let out = sup.cmd_apply(&ApplyScope::All, true).unwrap();
        assert!(out.contains("restarted"), "{out}");
        wait_state(&sup, "up", ProgramState::Running);

        #[cfg(unix)]
        {
            // The restart must terminate the old process, not just replace
            // the handle: a spawn without a preceding stop would orphan it.
            let old = pid_up_before.expect("up had a pid before apply");
            // SAFETY: kill(pid, 0) only probes for the process' existence.
            let rc = unsafe { libc::kill(old as libc::pid_t, 0) };
            assert_eq!(rc, -1, "old up process {old} must have exited");
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH),
                "old up process {old} must be reaped"
            );
        }

        {
            let st = sup.state.lock().unwrap();
            assert_ne!(st.programs["up"].pid(), pid_up_before, "up was restarted");
            assert_eq!(
                st.programs["down"].state(),
                ProgramState::Stopped,
                "user-stopped stays down"
            );
        }
        assert!(
            out.contains("keep-stopped"),
            "result distinguishes the skipped one: {out}"
        );
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: --restart pulls up a program waiting in backoff (it
    /// crashed, the user never stopped it).
    #[test]
    fn apply_restart_flag_pulls_up_backoff_program() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.crashy]\ncommand = 'false'\nstartsecs = 0.0\nautorestart = 'always'\nrestart_backoff = 100.0\n",
        );
        // Start manually, let it die, land in backoff.
        {
            let mut st = sup.state.lock().unwrap();
            st.programs.get_mut("crashy").unwrap().spawn();
        }
        for _ in 0..100 {
            let st = sup.state.lock().unwrap();
            if st.programs["crashy"].state() == ProgramState::Backoff {
                break;
            }
            drop(st);
            std::thread::sleep(Duration::from_millis(20));
        }
        wait_state(&sup, "crashy", ProgramState::Backoff);

        let out = sup.cmd_apply(&ApplyScope::All, true).unwrap();
        // It restarts into starting/backoff again immediately.
        {
            let st = sup.state.lock().unwrap();
            let s = st.programs["crashy"].state();
            assert!(
                matches!(s, ProgramState::Starting | ProgramState::Backoff),
                "pulled up out of backoff, got {s:?}"
            );
        }
        assert!(out.contains("crashy"), "{out}");
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: a scoped apply leaves other apps' pending intact.
    #[test]
    fn scoped_apply_does_not_touch_other_apps() {
        let dir = std::env::temp_dir().join(format!("ak-test-scope-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        // Pin log_dir and state_dir per test: the shared defaults would let
        // the persisted user-stop record (state.json) leak across concurrent
        // tests.
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let a_file = dir.join("a.toml");
        let b_file = dir.join("b.toml");
        std::fs::write(
            &a_file,
            "[app]\nautostart = true\n[program.a]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        )
        .unwrap();
        std::fs::write(
            &b_file,
            "[app]\nautostart = true\n[program.b]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        )
        .unwrap();
        link_for_test(&a_file, &dir.join("app.d").join("a.toml"));
        link_for_test(&b_file, &dir.join("app.d").join("b.toml"));

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        wait_state(&sup, "a", ProgramState::Running);
        wait_state(&sup, "b", ProgramState::Running);
        let b_pid = sup.state.lock().unwrap().programs["b"].pid();

        // Change both on disk, apply only app a.
        std::fs::write(
            &a_file,
            "[app]\nautostart = true\n[program.a]\ncommand = 'sleep 60'\nstartsecs = 0.0\n",
        )
        .unwrap();
        std::fs::write(
            &b_file,
            "[app]\nautostart = true\n[program.b]\ncommand = 'sleep 90'\nstartsecs = 0.0\n",
        )
        .unwrap();
        let out = sup.cmd_apply(&ApplyScope::App("a".into()), false).unwrap();
        assert!(out.contains("update-and-restart"), "{out}");
        wait_state(&sup, "a", ProgramState::Running);

        {
            let st = sup.state.lock().unwrap();
            let cmd = |n: &str| {
                let p = &st.programs[n];
                format!("{} {}", p.def.command, p.def.args.join(" "))
            };
            assert_eq!(cmd("a"), "sleep 60");
            assert_eq!(cmd("b"), "sleep 30", "b untouched");
            assert_eq!(st.programs["b"].pid(), b_pid, "b never restarted");
            assert_eq!(
                st.pending.programs.len(),
                1,
                "b still pending: {:?}",
                st.pending.programs
            );
        }
        let _ = sup.shutdown_all();
    }

    /// configuration: a broken app file is isolated — no pending for it, the
    /// rest still detected.
    #[test]
    fn detect_isolates_broken_app_file() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "p", ProgramState::Running);
        std::fs::write(&app_file, "not [ valid toml").unwrap();
        let doc = sup.detect(true).unwrap();
        assert!(!doc.errors.is_empty(), "load failure reported: {doc:?}");
        assert!(
            doc.programs.is_empty(),
            "broken app contributes no pending: {doc:?}"
        );
        {
            let st = sup.state.lock().unwrap();
            let cmdline = format!(
                "{} {}",
                st.programs["p"].def.command,
                st.programs["p"].def.args.join(" ")
            );
            assert_eq!(cmdline, "sleep 30", "old definition kept");
        }
        let _ = sup.shutdown_all();
    }

    /// configuration (按应用粒度的热更新) / design D7 + 3.3: an edit limited
    /// to `[app] desc` / `[program.*] desc` hot-applies — the rescan publishes
    /// no pending, the pid stays, and the live record plus the projection see
    /// the new description immediately (`program_desc` included).
    #[test]
    fn metadata_only_rescan_refreshes_without_pending() {
        let (sup, app_file) = setup(
            "shop",
            "[app]\ndesc = \"first\"\nrestart = \"always\"\n\n\
             [program.web]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndesc = \"web-first\"\n",
        );
        wait_state(&sup, "web", ProgramState::Running);
        let pid = sup.state.lock().unwrap().programs["web"].pid();
        std::fs::write(
            &app_file,
            "[app]\ndesc = \"second\"\nrestart = \"always\"\n\n\
             [program.web]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndesc = \"web-second\"\n",
        )
        .unwrap();
        let doc = sup.detect(true).unwrap();
        assert!(
            doc.programs.is_empty(),
            "metadata-only edit produces no pending: {doc:?}"
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].pid(), pid, "pid unchanged");
            let app = st.apps.iter().find(|a| a.name == "shop").unwrap();
            assert_eq!(app.desc.as_deref(), Some("second"));
            let info = crate::server::program_info_state(&st, &st.programs["web"], None);
            assert_eq!(info.app.as_str(), "shop");
            assert_eq!(info.description.as_deref(), Some("second"));
            assert_eq!(info.program_desc.as_deref(), Some("web-second"));
        }
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(app_file.parent().unwrap());
    }

    /// apply-workflow: the load-failure lead-in says what is actually true —
    /// `kept old config` while the previously loaded definition is still
    /// managed, `not loaded` when a restart skipped the broken file at
    /// bootstrap and there is nothing to keep.
    #[cfg(unix)]
    #[test]
    fn detect_load_failure_names_what_is_kept() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "p", ProgramState::Running);
        std::fs::write(&app_file, "not [ valid toml").unwrap();
        let doc = sup.detect(true).unwrap();
        assert_eq!(doc.errors.len(), 1, "{doc:?}");
        assert!(
            doc.errors[0].starts_with("app[demo] kept old config: "),
            "{}",
            doc.errors[0]
        );
        let _ = sup.shutdown_all();

        // Broken at bootstrap: nothing was ever loaded, so nothing is kept.
        // Both failure kinds take the same lead-in (unparsable file, and a
        // file that parses but does not resolve).
        for (text, needle) in [
            ("not [ valid toml", "app config fails to parse"),
            (
                "[program.p]\ncommand = 'cat'\nuser = 'ak-no-such-account'\n",
                "invalid user",
            ),
        ] {
            let (sup, _) = setup("demo", text);
            let doc = sup.detect(true).unwrap();
            assert_eq!(doc.errors.len(), 1, "{doc:?}");
            let e = &doc.errors[0];
            assert!(
                e.starts_with("app[demo] not loaded: ") && e.contains(needle),
                "{e}"
            );
            let _ = sup.shutdown_all();
        }
    }

    /// apply-workflow: a newly registered autostart program starts on apply.
    #[test]
    fn apply_starts_newly_registered_app() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        let dir = app_file.parent().unwrap().to_path_buf();
        // Add a second program to the same app file (a "new" definition).
        std::fs::write(&app_file, "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n[program.q]\ncommand = 'sleep 30'\nstartsecs = 0.0\n").unwrap();
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("q"), "{out}");
        wait_state(&sup, "q", ProgramState::Running);
        let _ = dir;
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: removing a program from the file stops and drops it —
    /// after the guard-remove-until-stopped precheck, the apply is refused
    /// while that program is still live, so the drop needs a stop first.
    #[test]
    fn apply_removes_dropped_program() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n[program.q]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "q", ProgramState::Running);
        std::fs::write(
            &app_file,
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        )
        .unwrap();
        let err = sup.cmd_apply(&ApplyScope::All, false).unwrap_err();
        assert!(
            format!("{err:#}").contains("demo.q (running)"),
            "the live deletion refuses the batch: {err:#}"
        );
        let _ = sup.cmd_stop("q");
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("removed"), "{out}");
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.programs.contains_key("q"));
        }
        sup.shutdown_all();
    }

    /// guard-remove-until-stopped 1.2: the Remove command clears the loaded
    /// app, its programs and its registration record, and leaves no pending
    ///注销项 behind — while other apps' pending stays untouched.
    #[test]
    fn remove_app_is_atomic_and_leaves_no_pending() {
        let (sup, dir, files) = setup_apps(
            "remove-ok",
            &[
                (
                    "web",
                    "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
                ),
                (
                    "other",
                    "[app]\nrestart = \"always\"\n\n[program.other]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
                ),
            ],
        );
        wait_state(&sup, "web", ProgramState::Running);
        wait_state(&sup, "other", ProgramState::Running);
        // Give "other" a pending change so the removal must not swallow it.
        std::fs::write(
            &files["other"],
            "[app]\nrestart = \"always\"\n\n[program.other]\ncommand = 'sleep 45'\nstartsecs = 0.0\n",
        )
        .unwrap();
        sup.detect(true).unwrap();
        let other_pending = sup.state.lock().unwrap().pending.programs.len();
        assert_eq!(other_pending, 1);

        // stopping is not removable — stop web first (its record goes).
        let out = sup.cmd_app_fanout(FanoutKind::Stop, "web").unwrap();
        assert!(out.contains("web"), "{out}");
        {
            let st = sup.state.lock().unwrap();
            assert!(st.programs["web"].state().removable());
        }
        let outcome = sup.cmd_remove("web", false).unwrap();
        assert_eq!(outcome.app, "web");
        assert!(outcome.applied, "removal needs no apply");
        assert!(!outcome.deleted_file, "web is a link registration");
        assert_eq!(
            outcome.kept_config.as_deref(),
            Some(files["web"].to_string_lossy().as_ref()),
            "the external deployment body is reported as kept"
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.apps.iter().any(|a| a.name == "web"));
            assert!(!st.programs.contains_key("web"), "web's program is gone");
            assert!(st.programs.contains_key("other"), "other stays loaded");
            assert!(
                st.pending.programs.iter().all(|p| p.app != "web"),
                "no removal pending项: {:?}",
                st.pending.programs
            );
            assert!(
                st.pending.programs.iter().any(|p| p.app == "other"),
                "other's pending survives: {:?}",
                st.pending.programs
            );
            assert!(!st.user_stopped.contains("web"), "user-stop record cleared");
        }
        // The link record is gone, the deployment body is still there.
        assert!(!dir.join("app.d/web.toml").exists());
        assert!(files["web"].is_file());
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 1.2: a refusal leaves the running projection and the record intact.
    #[test]
    fn remove_app_refuses_a_running_program() {
        let (sup, dir, _files) = setup_apps(
            "remove-busy",
            &[(
                "web",
                "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
            )],
        );
        wait_state(&sup, "web", ProgramState::Running);
        let pid = sup.state.lock().unwrap().programs["web"].pid();
        let err = sup.cmd_remove("web", false).unwrap_err();
        match &err {
            RemoveError::Busy { app, blockers } => {
                assert_eq!(app, "web");
                assert_eq!(blockers.len(), 1);
                assert_eq!(blockers[0].0, "web");
                assert_eq!(blockers[0].1, ProgramState::Running);
            }
            other => panic!("expected Busy, got {other:?}"),
        }
        assert_eq!(err.http_status(), 409);
        assert!(err.to_string().contains("ak stop web"), "{err}");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].pid(), pid, "program untouched");
            assert!(st.apps.iter().any(|a| a.name == "web"), "still loaded");
        }
        assert!(dir.join("app.d/web.toml").exists(), "record untouched");
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 1.2: an unknown app is a 404-class refusal, not a deletion.
    #[test]
    fn remove_unknown_app_is_not_found() {
        let (sup, dir, _files) = setup_apps(
            "remove-unknown",
            &[(
                "web",
                "[app]\nrestart = \"no\"\n\n[program.web]\ncommand = 'true'\nstartsecs = 0.0\n",
            )],
        );
        let err = sup.cmd_remove("ghost", false).unwrap_err();
        assert!(matches!(err, RemoveError::UnknownApp(_)));
        assert_eq!(err.http_status(), 404);
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 1.2/1.3: a scaffold-generated record is deleted with the registration
    /// and `deleted_file` says so; exited/fatal programs are removable.
    #[test]
    fn remove_app_deletes_generated_record_and_allows_fatal() {
        let (sup, dir, _files) = setup_apps(
            "remove-generated",
            &[(
                "abc",
                "[app]\nrestart = \"always\"\n\n[program.abc]\ncommand = 'false'\nstartsecs = 0.5\nstartretries = 0\n",
            )],
        );
        // Make the program a generated file inside app_dir: replace the link
        // with a real file of the same content.
        let record = dir.join("app.d/abc.toml");
        let body = std::fs::read_to_string(&record).unwrap();
        std::fs::remove_file(&record).unwrap();
        std::fs::write(&record, &body).unwrap();
        // The command dies before startsecs with no retry budget → fatal.
        wait_state(&sup, "abc", ProgramState::Fatal);
        let outcome = sup.cmd_remove("abc", false).unwrap();
        assert!(outcome.deleted_file, "the generated record was deleted");
        assert!(outcome.kept_config.is_none(), "nothing external is kept");
        assert_eq!(outcome.config_path, record.display().to_string());
        assert!(!record.exists(), "generated record gone");
        assert!(
            !sup.state.lock().unwrap().programs.contains_key("abc"),
            "fatal program dropped"
        );
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 1.2/D3: when the registration record cannot be deleted, the failure is
    /// a server error (500), the runtime projection is left untouched, and the
    /// message never offers an apply as the remedy.
    #[test]
    fn remove_delete_failure_keeps_runtime_state() {
        let (sup, dir, _files) = setup_apps(
            "remove-delete-fail",
            &[(
                "web",
                "[app]\nrestart = \"no\"\n\n[program.web]\ncommand = 'true'\nstartsecs = 0.0\n",
            )],
        );
        // Replace the record with a directory: `remove_file` fails while the
        // path still exists, so the failure is deterministic (and needs no
        // permission tricks, which are meaningless when running as root).
        let record = dir.join("app.d/web.toml");
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir_all(&record).unwrap();
        let before = {
            let st = sup.state.lock().unwrap();
            (st.programs.len(), st.apps.len())
        };
        let err = sup.cmd_remove("web", false).unwrap_err();
        assert_eq!(err.http_status(), 500, "{err}");
        let msg = err.to_string();
        assert!(
            msg.contains("failed to remove the registration record"),
            "{msg}"
        );
        assert!(
            msg.contains("an apply will not fix this"),
            "no apply-as-remedy hint: {msg}"
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                (st.programs.len(), st.apps.len()),
                before,
                "no runtime state was cleaned up"
            );
            assert!(st.programs.contains_key("web"));
            assert!(st.apps.iter().any(|a| a.name == "web"));
        }
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// guard-remove-until-stopped (review): a registration whose body fails to
    /// parse is still removable. It is never loaded into `st.apps` (bootstrap
    /// and detection isolate it) and `registry::list` flags it `broken`, so a
    /// `broken.is_none()` filter on the target check would answer 404 and leave
    /// the operator without the one cleanup path the old local-delete CLI
    /// provided.
    #[test]
    fn remove_accepts_a_broken_registration_record() {
        let (sup, dir, files) = setup_apps(
            "remove-broken",
            &[(
                "other",
                "[app]\nrestart = \"no\"\n\n[program.other]\ncommand = 'true'\nstartsecs = 0.0\n",
            )],
        );
        // Register a second app whose body does not parse: link intact, TOML
        // broken. It is therefore neither loaded nor pending — only the
        // registry knows about it.
        let body = dir.join("web-appkeeper.toml");
        std::fs::write(&body, "not [ valid toml").unwrap();
        let record = dir.join("app.d/web.toml");
        link_for_test(&body, &record);
        sup.detect(true).unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.apps.iter().any(|a| a.name == "web"),
                "a broken app is not loaded"
            );
            let listed = registry::list(&st.config, &st.config_dir).unwrap();
            let entry = listed.iter().find(|a| a.name == "web").expect("listed");
            assert!(entry.broken.is_some(), "the record is broken: {entry:?}");
        }

        let outcome = sup
            .cmd_remove("web", false)
            .expect("a broken record must remain removable");
        assert_eq!(outcome.app, "web");
        assert!(!outcome.deleted_file, "web is a link registration");
        assert!(
            !outcome.already_unregistered,
            "the record existed and was deleted"
        );
        assert_eq!(
            outcome.kept_config.as_deref(),
            Some(body.to_string_lossy().as_ref()),
            "the (broken) external body is reported as kept"
        );
        assert!(!record.exists(), "the broken registration link is gone");
        assert!(body.is_file(), "the external body is never deleted");
        assert!(files["other"].is_file(), "other apps are untouched");
        assert!(sup.state.lock().unwrap().programs.contains_key("other"));
        // A second removal is now unknown — the record is really gone.
        assert!(matches!(
            sup.cmd_remove("web", false).unwrap_err(),
            RemoveError::UnknownApp(_)
        ));
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// guard-remove-until-stopped (review): a record deleted by hand must not
    /// turn removal into a 500. The app is still loaded (that is why the
    /// request resolved), so cleaning the runtime state and pending entries
    /// satisfies the removal — success, with `already_unregistered` telling the
    /// truth, and no claim that an apply is needed.
    #[test]
    fn remove_after_a_hand_deleted_record_succeeds() {
        let (sup, dir, files) = setup_apps(
            "remove-record-gone",
            &[
                (
                    "web",
                    "[app]\nrestart = \"no\"\n\n[program.web]\ncommand = 'true'\nstartsecs = 0.0\n",
                ),
                (
                    "other",
                    "[app]\nrestart = \"no\"\n\n[program.other]\ncommand = 'true'\nstartsecs = 0.0\n",
                ),
            ],
        );
        let record = dir.join("app.d/web.toml");
        std::fs::remove_file(&record).unwrap();
        // The detection pass now sees web as unregistered → pending注销项.
        sup.detect(true).unwrap();
        assert!(
            sup.state
                .lock()
                .unwrap()
                .pending
                .apps_removed
                .contains(&"web".to_string()),
            "the hand deletion is pending"
        );

        let outcome = sup.cmd_remove("web", false).expect("removal must not fail");
        assert_eq!(outcome.app, "web");
        assert!(
            outcome.already_unregistered,
            "the outcome reports the record was already gone"
        );
        assert!(!outcome.deleted_file);
        assert!(outcome.applied);
        let rendered = outcome.render();
        assert!(rendered.contains("already gone"), "{rendered}");
        assert!(rendered.contains("no apply needed"), "{rendered}");
        assert!(
            !rendered.contains("failed") && !rendered.contains("will not fix this"),
            "no failure/apply-as-remedy wording: {rendered}"
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.apps.iter().any(|a| a.name == "web"), "web dropped");
            assert!(!st.programs.contains_key("web"), "web's program dropped");
            assert!(st.programs.contains_key("other"), "other stays loaded");
            assert!(
                !st.pending.apps_removed.contains(&"web".to_string()),
                "the removal is not left pending: {:?}",
                st.pending.apps_removed
            );
        }
        assert!(!record.exists());
        assert!(files["web"].is_file(), "the external body is untouched");
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.1/3.2: a hand-deleted app whose programs are still running refuses
    /// the whole apply — no in-scope change (including other apps' changes and
    /// `--restart`) is applied, the disk deletion stays, pending is kept.
    #[test]
    fn apply_refuses_batch_when_deleted_app_still_runs() {
        let (sup, dir, files) = setup_apps(
            "apply-guard",
            &[
                (
                    "a",
                    "[app]\nrestart = \"always\"\n\n[program.a]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
                ),
                (
                    "b",
                    "[app]\nrestart = \"always\"\n\n[program.b]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
                ),
            ],
        );
        wait_state(&sup, "a", ProgramState::Running);
        wait_state(&sup, "b", ProgramState::Running);
        let a_pid = sup.state.lock().unwrap().programs["a"].pid();
        let b_pid = sup.state.lock().unwrap().programs["b"].pid();
        // Hand-delete app a's registration and change b's definition.
        std::fs::remove_file(dir.join("app.d/a.toml")).unwrap();
        std::fs::write(
            &files["b"],
            "[app]\nrestart = \"always\"\n\n[program.b]\ncommand = 'sleep 90'\nstartsecs = 0.0\n",
        )
        .unwrap();
        // The periodic detection would have published these; publish now.
        sup.detect(true).unwrap();
        for restart in [false, true] {
            let err = sup.cmd_apply(&ApplyScope::All, restart).unwrap_err();
            let msg = format!("{err:#}");
            assert!(
                msg.contains("still live") && msg.contains("a.a (running)"),
                "conflict lists the blocker: {msg}"
            );
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["a"].pid(), a_pid, "a untouched");
            assert_eq!(st.programs["b"].pid(), b_pid, "b's change not applied");
            assert_eq!(
                st.programs["b"].def.args,
                vec!["30".to_string()],
                "b keeps its old definition"
            );
            assert!(
                st.pending.programs.iter().any(|p| p.program == "b"),
                "b's pending survives refused apply: {:?}",
                st.pending.programs
            );
            drop(st);
            assert!(
                !dir.join("app.d/a.toml").exists(),
                "the on-disk deletion is not undone"
            );
        }
        // Out-of-scope apply does not block on a's deletion.
        let out = sup.cmd_apply(&ApplyScope::App("b".into()), false).unwrap();
        assert!(out.contains("update-and-restart"), "{out}");
        // After a stop, the full apply performs the removal. (The scoped apply
        // of b already dropped app a's record from the loaded set, so stop the
        // program by name.)
        let _ = sup.cmd_stop("a");
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("removed"), "{out}");
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.programs.contains_key("a"));
            assert!(!st.apps.iter().any(|x| x.name == "a"));
        }
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.1/3.2: a hand-deleted program inside a surviving app is refused
    /// while it is starting/backoff, and allowed once it is stopped.
    #[test]
    fn apply_refuses_deleted_program_that_is_live() {
        let (sup, dir, files) = setup_apps(
            "apply-prog-guard",
            &[(
                "demo",
                "[app]\nrestart = \"always\"\n\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n\n[program.q]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
            )],
        );
        wait_state(&sup, "p", ProgramState::Running);
        wait_state(&sup, "q", ProgramState::Running);
        // Drop program q from the definition while it still runs.
        std::fs::write(
            &files["demo"],
            "[app]\nrestart = \"always\"\n\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        )
        .unwrap();
        sup.detect(true).unwrap();
        let err = sup.cmd_apply(&ApplyScope::All, false).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("demo.q (running)"), "{msg}");
        {
            let st = sup.state.lock().unwrap();
            assert!(st.programs.contains_key("q"), "q not dropped");
            assert!(
                st.pending.programs.iter().any(|p| p.program == "q"),
                "deletion stays pending: {:?}",
                st.pending.programs
            );
        }
        // Stop q, then apply removes it.
        let _ = sup.cmd_stop("q");
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(out.contains("removed") && out.contains("demo.q"), "{out}");
        assert!(!sup.state.lock().unwrap().programs.contains_key("q"));
        sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// apply-workflow: cross-app validation failure aborts with no pending.
    #[test]
    fn detect_refuses_cross_app_conflict() {
        let dir = std::env::temp_dir().join(format!("ak-test-conflict-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        // Pin log_dir and state_dir per test: the shared defaults would let
        // the persisted user-stop record (state.json) leak across concurrent
        // tests.
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let a_file = dir.join("a.toml");
        let b_file = dir.join("b.toml");
        std::fs::write(&a_file, "[program.dup]\ncommand = 'true'\n").unwrap();
        std::fs::write(&b_file, "[program.dup]\ncommand = 'true'\n").unwrap();
        link_for_test(&a_file, &dir.join("app.d").join("a.toml"));
        link_for_test(&b_file, &dir.join("app.d").join("b.toml"));

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap(); // bootstrap reports, does not fail
        assert!(sup.detect(true).is_err(), "conflict refused");
        {
            let st = sup.state.lock().unwrap();
            assert!(st.pending.is_empty(), "no pending published on conflict");
        }
        let _ = sup.shutdown_all();
    }

    /// 1.3: bootstrap classifies by position — an `adhoc/` record (even one
    /// still carrying `[app]`) loads as a standalone program with no owner and
    /// produces no AppRecord; its `[app]` values only fill unset defaults.
    #[test]
    fn bootstrap_loads_adhoc_record_as_standalone_not_app() {
        let dir = std::env::temp_dir().join(format!("ak-test-standalone-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d").join("adhoc")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        // Old run product: `[app]` present, program-level values unset.
        std::fs::write(
            dir.join("app.d").join("adhoc").join("agent.toml"),
            "[app]\ndesc = 'old run'\nrestart_backoff = 2.5\n\n\
             [program.agent]\ncommand = 'true'\n",
        )
        .unwrap();

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(st.apps.is_empty(), "a standalone record is not an app");
            let p = st.programs.get("agent").expect("program loaded");
            assert!(p.def.is_standalone());
            assert_eq!(p.def.owner(), None);
            assert_eq!(
                p.def.restart_backoff, 2.5,
                "[app] values fill unset program defaults"
            );
        }
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A standalone record is removable through the ordinary remove path: the
    /// record file is deleted and the owner-less program dropped from state.
    #[test]
    fn remove_deletes_standalone_record_and_program() {
        let dir = std::env::temp_dir().join(format!("ak-test-standalone-rm-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d").join("adhoc")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let record = dir.join("app.d").join("adhoc").join("agent.toml");
        std::fs::write(&record, "[program.agent]\ncommand = 'true'\n").unwrap();

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        let outcome = sup.cmd_remove("agent", true).expect("standalone removal");
        assert!(outcome.deleted_file, "the run record is deleted");
        assert_eq!(outcome.programs, vec!["agent".to_string()]);
        assert!(!record.exists(), "record file removed");
        let st = sup.state.lock().unwrap();
        assert!(st.programs.is_empty(), "program dropped from state");
        assert!(st.apps.is_empty());
        drop(st);
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// apply-workflow: periodic detect picks up a disk edit without any
    /// command; the mtime fast path skips re-parsing unchanged files.
    #[test]
    fn periodic_detect_publishes_pending() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        wait_state(&sup, "p", ProgramState::Running);
        std::fs::write(
            &app_file,
            "[app]\nautostart = true\n[program.p]\ncommand = 'sleep 60'\nstartsecs = 0.0\n",
        )
        .unwrap();
        sup.detect(false).unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.pending.programs.len(), 1);
            assert_eq!(st.pending.programs[0].program, "p");
        }
        // Fast path: a second pass with no further edits is stable.
        sup.detect(false).unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.pending.programs.len(),
                1,
                "unchanged file re-detected from cache"
            );
        }
        let _ = sup.shutdown_all();
    }

    /// apply-workflow: render distinguishes changed / restarted / untouched.
    #[test]
    fn render_apply_groups_by_action() {
        let r = ApplyResult {
            programs: vec![
                ProgramAction {
                    app: "a".into(),
                    program: "x".into(),
                    changed: true,
                    action: "update-and-restart".into(),
                    result: "ok".into(),
                },
                ProgramAction {
                    app: "a".into(),
                    program: "y".into(),
                    changed: false,
                    action: "restart".into(),
                    result: "ok".into(),
                },
                ProgramAction {
                    app: "b".into(),
                    program: "z".into(),
                    changed: false,
                    action: "keep-stopped".into(),
                    result: "ok".into(),
                },
            ],
            apps_added: vec!["c".into()],
            apps_removed: vec![],
            daemon_hints: vec![],
            errors: vec![],
            summary: "applied".into(),
        };
        let out = render_apply(&r);
        assert!(out.contains("changed:") && out.contains("a.x -> update-and-restart"));
        assert!(out.contains("restarted (--restart):") && out.contains("a.y"));
        assert!(out.contains("untouched:") && out.contains("b.z (keep-stopped)"));
        assert!(out.contains("app[c] added"));
    }

    #[test]
    fn apply_scope_matching() {
        assert!(ApplyScope::All.matches("a", "x"));
        assert!(ApplyScope::App("a".into()).matches("a", "x"));
        assert!(!ApplyScope::App("a".into()).matches("b", "x"));
        assert!(ApplyScope::Program("a".into(), "x".into()).matches("a", "x"));
        assert!(!ApplyScope::Program("a".into(), "x".into()).matches("a", "y"));
        // A bare program target matches by name regardless of ownership
        // (app-internal or standalone) — D6.
        assert!(ApplyScope::ProgramName("x".into()).matches("a", "x"));
        assert!(ApplyScope::ProgramName("x".into()).matches("", "x"));
        assert!(!ApplyScope::ProgramName("x".into()).matches("a", "y"));
    }

    /// 3.4/D6: `apply <program>` addresses a standalone record by its global
    /// program name; the app scope never accepts a standalone name.
    #[test]
    fn apply_scope_program_name_addresses_standalone() {
        let (sup, dir, h) = adhoc_harness("apply-scope-sa");
        std::fs::create_dir_all(dir.join("app.d").join("adhoc")).unwrap();
        std::fs::write(
            dir.join("app.d").join("adhoc").join("agent.toml"),
            "[program.agent]\ncommand = 'true'\nrestart = 'no'\n",
        )
        .unwrap();
        sup.bootstrap().unwrap();
        assert!(
            matches!(
                resolve_apply_scope(&sup, None, Some("agent")).unwrap(),
                ApplyScope::ProgramName(p) if p == "agent"
            ),
            "a bare program name scopes to the standalone record"
        );
        assert!(
            resolve_apply_scope(&sup, Some("agent"), None).is_err(),
            "a standalone program is not an app"
        );
        assert!(resolve_apply_scope(&sup, None, Some("ghost")).is_err());
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// apply-workflow: the literal `all` resolves to the whole-registry
    /// scope in every request shape; real app/program names still scope.
    #[test]
    fn apply_scope_all_keyword_and_validation() {
        let (sup, _app_file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        // `all` is the reserved keyword; a program part has no meaning.
        assert!(
            resolve_apply_scope(&sup, Some("all"), Some("p"))
                .err()
                .is_some_and(|e| e.contains("full-scope")),
            "apply all <program> must be rejected"
        );
        assert!(matches!(
            resolve_apply_scope(&sup, None, None).unwrap(),
            ApplyScope::All
        ));
        // Real names scope down.
        assert!(
            matches!(
                resolve_apply_scope(&sup, Some("demo"), None).unwrap(),
                ApplyScope::App(a) if a == "demo"
            ),
            "app scope"
        );
        assert!(
            matches!(
                resolve_apply_scope(&sup, Some("demo"), Some("p")).unwrap(),
                ApplyScope::Program(a, p) if a == "demo" && p == "p"
            ),
            "program scope"
        );
        // Validation still rejects unknown names.
        assert!(resolve_apply_scope(&sup, Some("ghost"), None).is_err());
        assert!(resolve_apply_scope(&sup, Some("demo"), Some("ghost")).is_err());
        let _ = sup.shutdown_all();
    }

    /// A freshly registered app that is only pending (on disk, not applied
    /// into the daemon state yet) is still a valid app-scope target — the
    /// add → `apply <app>` flow (app-registry: --apply 在线一步生效).
    #[test]
    fn apply_scope_accepts_pending_new_app() {
        let (sup, app_file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        // Register a second app on disk without any reload/apply.
        let dir = app_file.parent().unwrap();
        let other = dir.join("other.toml");
        std::fs::write(
            &other,
            "[app]\nautostart = false\n[program.q]\ncommand = 'sleep 30'\n",
        )
        .unwrap();
        link_for_test(&other, &dir.join("app.d").join("other.toml"));
        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.apps.iter().any(|a| a.name == "other"),
                "other is not loaded into state yet"
            );
        }
        assert!(
            matches!(
                resolve_apply_scope(&sup, Some("other"), None).unwrap(),
                ApplyScope::App(a) if a == "other"
            ),
            "pending app is a valid apply target"
        );
        // Broken pending apps are not valid targets either.
        std::fs::write(&other, "not [ valid toml").unwrap();
        assert!(resolve_apply_scope(&sup, Some("other"), None).is_err());
        let _ = sup.shutdown_all();
    }

    // -- app fan-out --------------------------------------------------------

    fn fanout(sup: &Supervisor, kind: FanoutKind, app: &str) -> FanoutResult {
        let raw = sup
            .cmd_app_fanout(kind, app)
            .unwrap_or_else(|e| panic!("fanout {kind:?} {app} failed: {e:#}"));
        serde_json::from_str(&raw).expect("fan-out result is JSON")
    }

    fn names_of(fr: &FanoutResult) -> Vec<&str> {
        fr.programs.iter().map(|s| s.program.as_str()).collect()
    }

    /// actions: the fan-out start expands in dependency order, starts every
    /// program with the existing per-program logic (clearing user_stopped),
    /// and reports one line per program.
    #[test]
    fn app_fanout_start_orders_and_covers_user_stopped() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n\
             [program.a]\ncommand = 'sleep 30'\nstartsecs = 0.0\n\
             [program.b]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndepends_on = ['a']\n\
             [program.c]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndepends_on = ['b']\n",
        );
        let fr = fanout(&sup, FanoutKind::Start, "demo");
        assert_eq!(names_of(&fr), ["a", "b", "c"], "dependency order");
        for n in ["a", "b", "c"] {
            wait_state(&sup, n, ProgramState::Running);
        }
        assert!(fr.programs.iter().all(|s| !s.result.contains("error")));

        // The user stopped b; a fan-out start pulls it up again and clears
        // the marker (spawn clears user_stopped).
        {
            let mut st = sup.state.lock().unwrap();
            st.programs.get_mut("b").unwrap().stop();
        }
        wait_state(&sup, "b", ProgramState::Stopped);
        assert!(sup.state.lock().unwrap().programs["b"].user_stopped());

        let fr = fanout(&sup, FanoutKind::Start, "demo");
        assert_eq!(names_of(&fr), ["a", "b", "c"]);
        wait_state(&sup, "b", ProgramState::Running);
        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.programs["b"].user_stopped(),
                "fan-out start clears user_stopped"
            );
        }
        // a/c were already running: recorded, not an error.
        let b_res = &fr.programs[0].result;
        assert!(b_res.contains("already running"), "a: {b_res}");
        assert!(
            !fr.programs[1].result.contains("error"),
            "b: {}",
            fr.programs[1].result
        );
        let _ = sup.shutdown_all();
    }

    /// actions: fan-out stop runs in the reverse of the start order;
    /// restart bounces every program (stop+start) in start order.
    #[test]
    fn app_fanout_stop_is_reverse_and_restart_bounces() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n\
             [program.a]\ncommand = 'sleep 30'\nstartsecs = 0.0\n\
             [program.b]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndepends_on = ['a']\n\
             [program.c]\ncommand = 'sleep 30'\nstartsecs = 0.0\ndepends_on = ['b']\n",
        );
        fanout(&sup, FanoutKind::Start, "demo");
        for n in ["a", "b", "c"] {
            wait_state(&sup, n, ProgramState::Running);
        }
        let pids: Vec<Option<u32>> = {
            let st = sup.state.lock().unwrap();
            ["a", "b", "c"]
                .iter()
                .map(|n| st.programs[*n].pid())
                .collect()
        };

        let fr = fanout(&sup, FanoutKind::Stop, "demo");
        assert_eq!(names_of(&fr), ["c", "b", "a"], "stop is the reverse order");
        for n in ["a", "b", "c"] {
            wait_state(&sup, n, ProgramState::Stopped);
        }

        let fr = fanout(&sup, FanoutKind::Restart, "demo");
        assert_eq!(
            names_of(&fr),
            ["a", "b", "c"],
            "restart walks the start order"
        );
        for (i, n) in ["a", "b", "c"].iter().enumerate() {
            wait_state(&sup, n, ProgramState::Running);
            let st = sup.state.lock().unwrap();
            assert_ne!(
                st.programs[*n].pid(),
                pids[i],
                "{n} was replaced by the restart"
            );
        }
        let _ = sup.shutdown_all();
    }

    /// actions: unknown apps and (defensively) apps without programs are
    /// error paths, never silent no-ops.
    #[test]
    fn app_fanout_unknown_and_empty_apps() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\n",
        );
        {
            let mut st = sup.state.lock().unwrap();
            st.apps.push(AppRecord {
                name: "hollow".into(),
                path: PathBuf::new(),
                desc: None,
                priority: 0,
            });
        }
        let e = sup
            .cmd_app_fanout(FanoutKind::Start, "ghost")
            .err()
            .expect("unknown app must fail")
            .to_string();
        assert!(e.contains("unknown app"), "{e}");
        let e = sup
            .cmd_app_fanout(FanoutKind::Stop, "hollow")
            .err()
            .expect("app without programs must fail")
            .to_string();
        assert!(e.contains("no programs"), "{e}");
        let _ = sup.shutdown_all();
    }

    /// actions: signal reaches the child without touching the state machine;
    /// a stopped program has nothing to signal (SignalError branches).
    #[test]
    #[cfg(unix)]
    fn signal_delivery_and_error_branches() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\nautorestart = 'never'\n",
        );
        sup.cmd_start("p").unwrap();
        wait_state(&sup, "p", ProgramState::Running);
        let pid = sup.state.lock().unwrap().programs["p"].pid();

        let out = signal_program(&sup, "p", crate::platform::Signal::Usr1).unwrap();
        assert!(out.contains("delivered"), "{out}");
        // Immediately after delivery the state machine is untouched — the
        // program dies on its own and the next tick observes the exit.
        assert_eq!(
            sup.state.lock().unwrap().programs["p"].state(),
            ProgramState::Running,
            "signal must not change the state machine"
        );
        wait_state(&sup, "p", ProgramState::Exited);

        // Not running: nothing to deliver.
        let e = signal_program(&sup, "p", crate::platform::Signal::Term)
            .err()
            .unwrap();
        assert_eq!(e, SignalError::NotRunning);
        assert_eq!(e.http_status(), 409);
        // Unknown program.
        let e = signal_program(&sup, "ghost", crate::platform::Signal::Term)
            .err()
            .unwrap();
        assert_eq!(e, SignalError::UnknownProgram);
        assert_eq!(e.http_status(), 404);
        let _ = pid;
        let _ = sup.shutdown_all();
    }

    // -- web console lifecycle (config-driven-webui) ------------------------

    /// Spawn the resident manager thread like run_daemon does. Tests end it
    /// with [`end_manager`].
    fn spawn_manager(sup: &Arc<Supervisor>) -> std::thread::JoinHandle<()> {
        let sup2 = Arc::clone(sup);
        std::thread::Builder::new()
            .name("webui-manager-test".into())
            .spawn(move || webui_manager_loop(sup2))
            .unwrap()
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// Flip the daemon shutdown flag so the manager stops any console and
    /// returns, then join it.
    fn end_manager(sup: &Supervisor, mgr: std::thread::JoinHandle<()>) {
        sup.state
            .lock()
            .unwrap()
            .shutdown
            .store(true, Ordering::SeqCst);
        mgr.join().unwrap();
    }

    fn wait_applied_ok(sup: &Supervisor, generation: u64) -> String {
        let (ok, note) = sup.webui.wait_applied(generation, Duration::from_secs(10));
        assert!(ok, "manager converged: {note}");
        note
    }

    /// An enabled intent with a fixed token. The manager refuses an empty
    /// token (there is no unauthenticated console), so tests that want a
    /// serving console always inject one.
    fn intent(listen: &str) -> WebuiIntent {
        WebuiIntent {
            enabled: true,
            listen: listen.to_string(),
            mode: WebuiTokenMode::Fixed("test-token".to_string()),
            token: "test-token".to_string(),
        }
    }

    /// manager: an enabled intent starts the console, a disabled one stops
    /// it and closes the port (reload 动态开关的服务端机制).
    #[test]
    fn webui_manager_follows_intent_on_and_off() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let listen = format!("127.0.0.1:{}", free_port());
        let mgr = spawn_manager(&sup);

        let generation = sup.webui.set_desired(intent(&listen));
        let note = wait_applied_ok(&sup, generation);
        assert!(
            note.contains("serving on http://"),
            "note names the serving URL: {note}"
        );
        assert!(
            std::net::TcpStream::connect(&listen).is_ok(),
            "console reachable once enabled"
        );

        let generation = sup.webui.set_desired(WebuiIntent::disabled());
        let note = wait_applied_ok(&sup, generation);
        assert_eq!(note, "webui console disabled");
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            std::net::TcpStream::connect(&listen).is_err(),
            "console port closed after disable"
        );
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// manager: a listen change stops the old instance and binds the new
    /// address (reload 换址重绑).
    #[test]
    fn webui_manager_rebinds_on_listen_change() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let old = format!("127.0.0.1:{}", free_port());
        let new = format!("127.0.0.1:{}", free_port());
        let mgr = spawn_manager(&sup);

        let generation = sup.webui.set_desired(intent(&old));
        wait_applied_ok(&sup, generation);
        assert!(std::net::TcpStream::connect(&old).is_ok());

        let generation = sup.webui.set_desired(intent(&new));
        wait_applied_ok(&sup, generation);
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            std::net::TcpStream::connect(&old).is_err(),
            "old port released after rebind"
        );
        assert!(
            std::net::TcpStream::connect(&new).is_ok(),
            "new port serving after rebind"
        );
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// manager: binding a taken port degrades non-fatally (D5) — the daemon
    /// stays alive, the failure is reported, and the next intent change
    /// (once the port is free again) recovers. `snapshot()` reports the same
    /// outcome (`serving == false`, non-empty error) for `/v1/webui`.
    #[test]
    fn webui_bind_failure_degrades_then_recovers() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = format!("{}", blocker.local_addr().unwrap());
        let mgr = spawn_manager(&sup);

        let generation = sup.webui.set_desired(intent(&taken));
        let (ok, note) = sup.webui.wait_applied(generation, Duration::from_secs(10));
        assert!(!ok, "occupied port must not report success: {note}");
        assert!(
            note.contains("unavailable") && note.contains("reload to retry"),
            "note explains the degradation and the retry path: {note}"
        );
        // design D10: the endpoint-facing snapshot tells the same story.
        let snap = sup.webui.snapshot();
        assert!(snap.intent.enabled);
        assert!(!snap.serving, "a failed bind is not serving");
        assert!(snap.error.is_some(), "the failure note survives");
        // The daemon itself is unaffected.
        assert!(!sup.state.lock().unwrap().shutdown.load(Ordering::SeqCst));

        // Free the port and re-publish the same intent: the manager retries.
        drop(blocker);
        std::thread::sleep(Duration::from_millis(100));
        let generation = sup.webui.set_desired(intent(&taken));
        wait_applied_ok(&sup, generation);
        assert!(
            std::net::TcpStream::connect(&taken).is_ok(),
            "console serving after the port freed up"
        );
        assert!(sup.webui.snapshot().serving);
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// manager: an enabled intent with an empty token (the auto-token
    /// generation failed) degrades like a bind failure — never an empty
    /// credential on the wire (design D3/D4).
    #[test]
    fn webui_without_a_token_never_serves() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let listen = format!("127.0.0.1:{}", free_port());
        let mgr = spawn_manager(&sup);

        let generation = sup.webui.set_desired(WebuiIntent {
            enabled: true,
            listen: listen.clone(),
            mode: WebuiTokenMode::Auto,
            token: String::new(),
        });
        let (ok, note) = sup.webui.wait_applied(generation, Duration::from_secs(10));
        assert!(!ok, "an empty token must never serve: {note}");
        assert!(
            note.contains("random source"),
            "the note names the generation failure: {note}"
        );
        let snap = sup.webui.snapshot();
        assert!(!snap.serving);
        assert!(snap.error.is_some());
        assert!(
            std::net::TcpStream::connect(&listen).is_err(),
            "nothing was bound"
        );
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// The intent mapping is the single source for both startup (`run_daemon`)
    /// and reload (`cmd_reload`): section absent = disabled, bare section =
    /// enabled at the built-in default listen, explicit listen passes through
    /// (webui-api: 启动时按配置伺服; configuration: `listen` 缺省 127.0.0.1:9877).
    /// An unconfigured `auth_token` resolves to a generated auto token.
    #[test]
    fn webui_intent_from_config_maps_presence_and_default() {
        let off: DaemonConfig = toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        assert_eq!(
            WebuiIntent::from_config(&off, None),
            WebuiIntent::disabled()
        );
        // A bare `[webui]` table enables the console at the default address.
        let bare: DaemonConfig = toml::from_str("[webui]\n").unwrap();
        let bare_intent = WebuiIntent::from_config(&bare, None);
        assert!(bare_intent.enabled);
        assert_eq!(bare_intent.listen, crate::config::DEFAULT_WEBUI_LISTEN);
        assert_eq!(bare_intent.mode, WebuiTokenMode::Auto);
        assert_eq!(bare_intent.token.len(), 64, "auto token is generated");
        // An explicit listen passes through verbatim.
        let explicit: DaemonConfig =
            toml::from_str("[webui]\nlisten = '0.0.0.0:8080'\nauth_token = 's3cr3t'\n").unwrap();
        let explicit_intent = WebuiIntent::from_config(&explicit, None);
        assert!(explicit_intent.enabled);
        assert_eq!(explicit_intent.listen, "0.0.0.0:8080");
        assert_eq!(explicit_intent.mode, WebuiTokenMode::Fixed("s3cr3t".into()));
        assert_eq!(explicit_intent.token, "s3cr3t");
        // The reserved `auto` behaves exactly like "unconfigured".
        let auto: DaemonConfig = toml::from_str("[webui]\nauth_token = 'auto'\n").unwrap();
        let auto_intent = WebuiIntent::from_config(&auto, None);
        assert_eq!(auto_intent.mode, WebuiTokenMode::Auto);
        assert_eq!(auto_intent.token.len(), 64);
    }

    /// design D4's keep/rotate table, resolved at reload time:
    /// auto→auto keeps the token, off→on / fixed→auto generate a new one, and
    /// auto→fixed adopts the configured value. A `listen` change rotates too
    /// (the console rebinds on a different origin anyway).
    #[test]
    fn webui_intent_rotation_table() {
        let auto_cfg: DaemonConfig =
            toml::from_str("[webui]\nlisten = '127.0.0.1:9001'\n").unwrap();
        let first = WebuiIntent::from_config(&auto_cfg, None);
        assert_eq!(first.mode, WebuiTokenMode::Auto);
        assert!(!first.token.is_empty());

        // auto → auto with an unchanged listen: keep (browser sessions and
        // stored tokens survive a routine reload).
        let again = WebuiIntent::from_config(&auto_cfg, Some(&first));
        assert_eq!(again.token, first.token);
        assert_eq!(again.mode, WebuiTokenMode::Auto);

        // auto → auto with a changed listen: rotate (new origin, new bind).
        let moved_cfg: DaemonConfig =
            toml::from_str("[webui]\nlisten = '127.0.0.1:9002'\n").unwrap();
        let moved = WebuiIntent::from_config(&moved_cfg, Some(&first));
        assert_ne!(moved.token, first.token);
        assert_eq!(moved.listen, "127.0.0.1:9002");

        // off → on: generate (the previous intent is disabled).
        let off = WebuiIntent::disabled();
        let reopened = WebuiIntent::from_config(&auto_cfg, Some(&off));
        assert_ne!(reopened.token, first.token);
        assert_eq!(reopened.token.len(), 64);

        // fixed → auto: generate, never reuse the fixed value.
        let fixed = WebuiIntent::from_config(
            &toml::from_str::<DaemonConfig>(
                "[webui]\nlisten = '127.0.0.1:9001'\nauth_token = 's3cr3t'\n",
            )
            .unwrap(),
            None,
        );
        let back_to_auto = WebuiIntent::from_config(&auto_cfg, Some(&fixed));
        assert_eq!(back_to_auto.mode, WebuiTokenMode::Auto);
        assert_ne!(back_to_auto.token, "s3cr3t");
        assert_eq!(back_to_auto.token.len(), 64);

        // auto → fixed: adopt the configured value (old sessions invalid).
        let to_fixed = WebuiIntent::from_config(
            &toml::from_str::<DaemonConfig>(
                "[webui]\nlisten = '127.0.0.1:9001'\nauth_token = 'n3w'\n",
            )
            .unwrap(),
            Some(&first),
        );
        assert_eq!(to_fixed.mode, WebuiTokenMode::Fixed("n3w".into()));
        assert_eq!(to_fixed.token, "n3w");
    }

    /// reload (task 2.5): resolving the same auto config twice — as
    /// A published-but-unconverged intent is not serving: during the reload
    /// window the console still runs the old credential, so `/v1/webui` must
    /// report `serving: false` (and therefore withhold the token). The same
    /// holds for auto→fixed, where the live token is still the auto one.
    #[test]
    fn webui_snapshot_is_not_serving_until_the_generation_converges() {
        let control = WebuiControl::new();
        let auto = |listen: &str, token: &str| WebuiIntent {
            enabled: true,
            listen: listen.to_string(),
            mode: WebuiTokenMode::Auto,
            token: token.to_string(),
        };

        // fixed → auto: the manager has applied the fixed intent.
        let g1 = control.set_desired(WebuiIntent {
            enabled: true,
            listen: "127.0.0.1:9101".into(),
            mode: WebuiTokenMode::Fixed("s3cr3t".into()),
            token: "s3cr3t".into(),
        });
        control.mark_applied(g1, true, "serving".into());
        assert!(control.snapshot().serving);

        // New auto intent published; the manager still holds the fixed one.
        let g2 = control.set_desired(auto("127.0.0.1:9101", "new-auto-token"));
        assert!(g2 > g1);
        let snap = control.snapshot();
        assert!(!snap.serving, "pending generation must not be serving");
        assert!(snap.error.is_none(), "a pending switch is not an error");
        assert_eq!(snap.intent.mode, WebuiTokenMode::Auto);

        // A late result from the previous generation does not count either.
        control.mark_applied(g1, true, "late".into());
        assert!(!control.snapshot().serving);

        // Convergence on the new generation restores serving.
        control.mark_applied(g2, true, "serving".into());
        assert!(control.snapshot().serving);

        // auto → fixed: same window, live token is still the auto one.
        let g3 = control.set_desired(WebuiIntent {
            enabled: true,
            listen: "127.0.0.1:9101".into(),
            mode: WebuiTokenMode::Fixed("n3w".into()),
            token: "n3w".into(),
        });
        assert!(
            !control.snapshot().serving,
            "auto→fixed window is not serving"
        );
        control.mark_applied(g3, true, "serving".into());
        assert!(control.snapshot().serving);
    }

    /// `cmd_reload` does with the previous intent — keeps the live token and
    /// re-publishes an intent the manager already satisfies (no rebind).
    #[test]
    fn webui_reload_keeps_the_auto_token_without_rebinding() {
        let (sup, _) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let listen = format!("127.0.0.1:{}", free_port());
        let cfg: DaemonConfig =
            toml::from_str(&format!("[webui]\nlisten = \"{listen}\"\n")).unwrap();
        let mgr = spawn_manager(&sup);

        let first = WebuiIntent::from_config(&cfg, None);
        let generation = sup.webui.set_desired(first.clone());
        wait_applied_ok(&sup, generation);
        let live = first.token.clone();
        assert_eq!(
            sup.console_auth.lock().unwrap().token(),
            live,
            "the router enforces the generated token"
        );

        // Second reload: previous intent handed in, token preserved.
        let second = WebuiIntent::from_config(&cfg, Some(&sup.webui.snapshot().intent));
        assert_eq!(second.token, live);
        let generation = sup.webui.set_desired(second);
        wait_applied_ok(&sup, generation);
        assert_eq!(
            sup.console_auth.lock().unwrap().token(),
            live,
            "no rotation on an unchanged auto config"
        );
        assert!(
            std::net::TcpStream::connect(&listen).is_ok(),
            "the console stayed up"
        );
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// reload: an unchanged `[webui]` section re-publishes the same intent and
    /// must NOT bounce the console (a live TCP connection survives), while an
    /// invalid section fails the whole reload with the serving console
    /// untouched (webui-api: reload 时 [webui] 段非法 → 保持既有伺服状态不变),
    /// and a later valid section converges again.
    #[test]
    #[cfg(unix)]
    fn reload_invalid_webui_keeps_serving_and_recovers() {
        use std::io::Read as _;
        let (sup, _app_file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let cfg_path = sup.config_path();
        let mgr = spawn_manager(&sup);
        let port_a = free_port();
        let addr_a = format!("127.0.0.1:{port_a}");

        // Serving on A.
        std::fs::write(
            &cfg_path,
            format!("[webui]\nlisten = '127.0.0.1:{port_a}'\n"),
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains(&format!("webui: webui console serving on http://{addr_a}")),
            "reload reports the converged console: {out}"
        );
        // A live connection the reload must not disturb.
        let mut held = std::net::TcpStream::connect(&addr_a).unwrap();
        held.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();

        // Unchanged section: the intent is republished, the console is not
        // rebound (the held connection never sees an EOF).
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains(&format!("webui: webui console serving on http://{addr_a}")),
            "an unchanged section still reports serving: {out}"
        );
        std::thread::sleep(Duration::from_millis(150));
        let mut buf = [0u8; 16];
        match held.read(&mut buf) {
            Ok(0) => panic!("the console was rebound on an unchanged reload"),
            Ok(_) => {} // unsolicited data would be harmless
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => panic!("the held connection broke on an unchanged reload: {e}"),
        }

        // Invalid section: the whole reload fails, A keeps serving.
        std::fs::write(&cfg_path, "[webui]\nlisten = 'no-host-or-port'\n").unwrap();
        let err = sup
            .cmd_reload()
            .err()
            .expect("invalid [webui] fails reload");
        assert!(
            err.to_string().contains("webui.listen"),
            "the error names the offending key: {err:#}"
        );
        assert!(
            std::net::TcpStream::connect(&addr_a).is_ok(),
            "the serving console is untouched by the failed reload"
        );

        // Recovery: a valid section converges again.
        std::fs::write(
            &cfg_path,
            format!("[webui]\nlisten = '127.0.0.1:{port_a}'\n"),
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains("webui: webui console serving on http://"),
            "reload recovers the console: {out}"
        );
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    /// reload: the `[webui]` section is hot-applied (off→on→rebind→off),
    /// an invalid section fails the whole reload leaving the console
    /// untouched, and daemon hints still render (回归：[daemon] 语义不变).
    #[test]
    #[cfg(unix)]
    fn reload_hot_applies_webui_and_keeps_daemon_hints() {
        let (sup, _app_file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand = 'true'\nstartsecs = 0.0\n",
        );
        let cfg_path = sup.config_path();
        let mgr = spawn_manager(&sup);

        // off → on.
        let port_a = free_port();
        std::fs::write(
            &cfg_path,
            format!("[webui]\nlisten = '127.0.0.1:{port_a}'\n"),
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains(&format!(
                "webui: webui console serving on http://127.0.0.1:{port_a}"
            )),
            "reload reports the converged console: {out}"
        );
        assert!(std::net::TcpStream::connect(&format!("127.0.0.1:{port_a}")).is_ok());

        // Rebind: listen change.
        let port_b = free_port();
        std::fs::write(
            &cfg_path,
            format!("[webui]\nlisten = '127.0.0.1:{port_b}'\n"),
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains(&format!("serving on http://127.0.0.1:{port_b}")),
            "reload reports the new address: {out}"
        );
        std::thread::sleep(Duration::from_millis(150));
        assert!(std::net::TcpStream::connect(&format!("127.0.0.1:{port_a}")).is_err());
        assert!(std::net::TcpStream::connect(&format!("127.0.0.1:{port_b}")).is_ok());

        // on → off.
        std::fs::write(&cfg_path, "").unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains("webui: webui console disabled"),
            "reload reports the disabled console: {out}"
        );
        assert!(std::net::TcpStream::connect(&format!("127.0.0.1:{port_b}")).is_err());

        // Invalid listen: the whole reload fails, console stays off.
        std::fs::write(&cfg_path, "[webui]\nlisten = 'no-host-or-port'\n").unwrap();
        let err = sup
            .cmd_reload()
            .err()
            .expect("invalid [webui] fails reload");
        assert!(
            err.to_string().contains("webui.listen"),
            "the error names the offending key: {err:#}"
        );

        // Regression: [daemon] changes still produce restart hints, and webui
        // diffs never appear in pending.
        let port_c = free_port();
        let sock_c = cfg_path.with_extension("sock");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nsocket = {:?}\n[webui]\nlisten = '127.0.0.1:{port_c}'\n",
                sock_c.to_string_lossy()
            ),
        )
        .unwrap();
        let out = sup.cmd_reload().unwrap();
        assert!(
            out.contains("daemon socket changed: restart appkeeper to apply"),
            "daemon hint still renders: {out}"
        );
        assert!(out.contains("webui:"), "webui note appended: {out}");
        {
            let st = sup.state.lock().unwrap();
            assert!(
                st.pending
                    .daemon_hints
                    .iter()
                    .any(|h| h.contains("daemon socket changed")),
                "hint recorded in pending"
            );
            assert!(
                st.pending.programs.is_empty() && st.pending.apps_added.is_empty(),
                "webui section must not create pending entries"
            );
        }
        end_manager(&sup, mgr);
        let _ = sup.shutdown_all();
    }

    // -- restart policy / user-stop record (tasks 1.2 / 1.3 / 1.4) ----------

    /// process-management: daemon start pulls up per `restart` policy — `no`
    /// stays stopped, `always`/`on-failure` run, `unless-stopped` runs only
    /// without a persisted record.
    #[test]
    fn bootstrap_pull_up_follows_restart_policy() {
        let (sup, _) = setup(
            "demo",
            "[program.none]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'no'\n\
             [program.always]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n\
             [program.fail]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'on-failure'\n\
             [program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n",
        );
        wait_state(&sup, "always", ProgramState::Running);
        wait_state(&sup, "fail", ProgramState::Running);
        wait_state(&sup, "unless", ProgramState::Running);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["none"].state(), ProgramState::Stopped);
        }
        let _ = sup.shutdown_all();
    }

    /// process-management: `unless-stopped` consults the persisted record;
    /// an explicit stop writes it, an explicit start clears it, and shutdown
    /// does not write it (always ignores it).
    #[test]
    fn user_stop_record_write_clear_and_shutdown() {
        let (sup, _) = setup(
            "demo",
            "[program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n\
             [program.always]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n",
        );
        wait_state(&sup, "unless", ProgramState::Running);
        wait_state(&sup, "always", ProgramState::Running);

        // Explicit stop writes the record; explicit start clears it.
        sup.cmd_stop("unless").unwrap();
        assert!(sup.state.lock().unwrap().user_stopped.contains("unless"));
        // The record is on disk, in the state dir (not log_dir).
        let state_dir = sup.state.lock().unwrap().state_dir.clone();
        let on_disk = std::fs::read_to_string(state_dir.join("state.json")).unwrap();
        assert!(on_disk.contains("unless"), "record persisted: {on_disk}");
        sup.cmd_start("unless").unwrap();
        assert!(!sup.state.lock().unwrap().user_stopped.contains("unless"));

        // Shutdown stops everything but writes no record.
        sup.cmd_stop("always").unwrap();
        assert!(sup.state.lock().unwrap().user_stopped.contains("always"));
        sup.shutdown_all();
        assert!(
            sup.state.lock().unwrap().user_stopped.contains("always"),
            "shutdown does not touch the set (the stop above did)"
        );
    }

    /// process-management: the record survives a daemon restart — a new
    /// supervisor built over the same state_dir reads it back and holds an
    /// `unless-stopped` program down, while `always` is pulled up regardless.
    #[test]
    fn user_stop_record_persists_across_daemon_restart() {
        let dir = std::env::temp_dir().join(format!("ak-test-persist-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                logs.to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let app_file = dir.join(config::DECLARATION_FILE);
        std::fs::write(
            &app_file,
            "[program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n\
             [program.always]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n",
        )
        .unwrap();
        link_for_test(&app_file, &dir.join("app.d").join("demo.toml"));

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        wait_state(&sup, "unless", ProgramState::Running);
        wait_state(&sup, "always", ProgramState::Running);
        sup.cmd_stop("unless").unwrap();
        sup.cmd_stop("always").unwrap();
        let _ = sup.shutdown_all();

        // A fresh daemon over the same workspace.
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup2 = Supervisor::new(config, &dir).unwrap();
        sup2.set_config_path(&cfg_path);
        sup2.bootstrap().unwrap();
        wait_state(&sup2, "always", ProgramState::Running);
        {
            let st = sup2.state.lock().unwrap();
            assert_eq!(
                st.programs["unless"].state(),
                ProgramState::Stopped,
                "unless-stopped stays down across a daemon restart"
            );
        }
        let _ = sup2.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A corrupt state.json is tolerated: the daemon starts with an empty
    /// user-stop set (worst case one extra pull-up) instead of failing.
    #[test]
    fn corrupt_state_file_is_tolerated() {
        let dir = std::env::temp_dir().join(format!("ak-test-state-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("state.json"), "{ not json").unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                logs.to_string_lossy(),
                state.to_string_lossy(),
            ),
        )
        .unwrap();
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).expect("a corrupt state file must not abort");
        assert!(sup.state.lock().unwrap().user_stopped.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// harden-daemon-autostart 2.3: the record lives in the explicit state
    /// dir and survives a `log_dir` change — changing (or clearing) the logs
    /// must not touch the persistent state.
    #[test]
    fn state_dir_holds_the_record_independently_of_log_dir() {
        let dir = std::env::temp_dir().join(format!("ak-test-statedir-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let app_file = dir.join(config::DECLARATION_FILE);
        std::fs::write(
            &app_file,
            "[program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n",
        )
        .unwrap();
        link_for_test(&app_file, &dir.join("app.d").join("demo.toml"));

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        wait_state(&sup, "unless", ProgramState::Running);
        sup.cmd_stop("unless").unwrap();

        // The record landed in the state dir; log_dir has none.
        let state_dir = sup.state.lock().unwrap().state_dir.clone();
        assert_eq!(state_dir, dir.join("state"));
        assert!(state_dir.join("state.json").exists(), "record in state dir");
        assert!(
            !dir.join("logs").join("state.json").exists(),
            "the record must not fall back into log_dir"
        );
        let _ = sup.shutdown_all();

        // A fresh daemon over a DIFFERENT log_dir (simulating a move or a
        // cleanup) still reads the record: the program stays stopped.
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs-moved").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup2 = Supervisor::new(config, &dir).unwrap();
        sup2.set_config_path(&cfg_path);
        sup2.bootstrap().unwrap();
        {
            let st = sup2.state.lock().unwrap();
            assert_eq!(
                st.programs["unless"].state(),
                ProgramState::Stopped,
                "the record survives a log_dir change"
            );
        }
        let _ = sup2.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// harden-daemon-autostart 2.3: a state dir that cannot be created only
    /// warns — the daemon starts anyway and keeps the record in log_dir.
    #[test]
    fn unusable_state_dir_falls_back_to_log_dir() {
        let dir = std::env::temp_dir().join(format!("ak-test-statefb-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        // A regular file occupies the state-dir path: creating the directory
        // there can never succeed.
        std::fs::write(dir.join("state"), "not a directory").unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup =
            Supervisor::new(config, &dir).expect("an unusable state dir must not block startup");
        assert_eq!(
            sup.state.lock().unwrap().state_dir,
            dir.join("logs"),
            "the effective state dir falls back to log_dir"
        );
        sup.set_config_path(&cfg_path);
        std::fs::write(
            &dir.join(config::DECLARATION_FILE),
            "[program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n",
        )
        .unwrap();
        link_for_test(
            &dir.join(config::DECLARATION_FILE),
            &dir.join("app.d").join("demo.toml"),
        );
        sup.bootstrap().unwrap();
        wait_state(&sup, "unless", ProgramState::Running);
        sup.cmd_stop("unless").unwrap();
        assert!(
            dir.join("logs").join("state.json").exists(),
            "the record lands in the fallback location"
        );
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// harden-daemon-autostart 2.4: the one-time legacy-record migration —
    /// (a) migrate when the target is free (and remove the old file),
    /// (b) never overwrite an existing target record, (c) no legacy file is
    /// a no-op.
    #[test]
    fn record_migration_three_inputs() {
        let dir = std::env::temp_dir().join(format!("ak-test-migrate-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        let old_dir = dir.join("logs");
        let state_dir = dir.join("state");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();

        // (a) legacy record + free target → migrated, old file removed.
        std::fs::write(old_dir.join("state.json"), r#"{"user_stopped": ["web"]}"#).unwrap();
        assert_eq!(
            migrate_user_stopped_record(&old_dir, &state_dir),
            RecordMigration::Migrated
        );
        let migrated = std::fs::read_to_string(state_dir.join("state.json")).unwrap();
        assert!(
            migrated.contains("web"),
            "the record content is preserved: {migrated}"
        );
        assert!(
            !old_dir.join("state.json").exists(),
            "the legacy file is cleaned up"
        );

        // (b) existing target record → the legacy file is left alone and the
        // target is untouched (MUST NOT overwrite).
        std::fs::write(
            old_dir.join("state.json"),
            r#"{"user_stopped": ["legacy"]}"#,
        )
        .unwrap();
        std::fs::write(
            state_dir.join("state.json"),
            r#"{"user_stopped": ["current"]}"#,
        )
        .unwrap();
        assert_eq!(
            migrate_user_stopped_record(&old_dir, &state_dir),
            RecordMigration::TargetAlreadyPresent
        );
        assert!(
            std::fs::read_to_string(state_dir.join("state.json"))
                .unwrap()
                .contains("current"),
            "the target record was not overwritten"
        );
        assert!(old_dir.join("state.json").exists());

        // (c) no legacy file → nothing to do.
        std::fs::remove_file(old_dir.join("state.json")).unwrap();
        std::fs::remove_file(state_dir.join("state.json")).unwrap();
        assert_eq!(
            migrate_user_stopped_record(&old_dir, &state_dir),
            RecordMigration::NothingToMigrate
        );
        assert!(!state_dir.join("state.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// harden-daemon-autostart 2.4 (startup integration): a legacy
    /// `<log_dir>/state.json` is migrated and takes effect on the first
    /// start — the program is NOT pulled up and the old file is gone.
    #[test]
    fn legacy_record_migrates_and_holds_program_down_at_startup() {
        let dir = std::env::temp_dir().join(format!("ak-test-legacy-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("state.json"), r#"{"user_stopped": ["unless"]}"#).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                logs.to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let app_file = dir.join(config::DECLARATION_FILE);
        std::fs::write(
            &app_file,
            "[program.unless]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'unless-stopped'\n\
             [program.always]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n",
        )
        .unwrap();
        link_for_test(&app_file, &dir.join("app.d").join("demo.toml"));

        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        wait_state(&sup, "always", ProgramState::Running);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["unless"].state(),
                ProgramState::Stopped,
                "the migrated record still holds unless-stopped down"
            );
        }
        assert!(
            sup.state
                .lock()
                .unwrap()
                .state_dir
                .join("state.json")
                .exists()
        );
        assert!(
            !logs.join("state.json").exists(),
            "the legacy file is cleaned up after the migration"
        );
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// apply-workflow: apply pulls a new program up per its `restart` policy —
    /// `no` only registers (action "none"), `always` starts (action "start").
    #[test]
    fn apply_new_program_follows_restart_policy() {
        let (sup, app_file) = setup(
            "demo",
            "[program.seed]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'no'\n",
        );
        std::fs::write(
            &app_file,
            "[program.seed]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'no'\n\
             [program.down]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'no'\n\
             [program.up]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n",
        )
        .unwrap();
        let out = sup.cmd_apply(&ApplyScope::All, false).unwrap();
        assert!(
            out.contains("down -> none"),
            "no-policy program not started: {out}"
        );
        wait_state(&sup, "up", ProgramState::Running);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["down"].state(), ProgramState::Stopped);
        }
        let _ = sup.shutdown_all();
    }

    /// task 1.4: changing only the `restart` field is detected as a pending
    /// change (the field participates in the definition hash).
    #[test]
    fn detect_treats_restart_change_as_pending() {
        let (sup, app_file) = setup(
            "demo",
            "[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'no'\n",
        );
        let doc = sup.detect(true).unwrap();
        assert!(doc.programs.is_empty(), "initial state is clean: {doc:?}");
        std::fs::write(
            &app_file,
            "[program.p]\ncommand = 'sleep 30'\nstartsecs = 0.0\nrestart = 'always'\n",
        )
        .unwrap();
        let doc = sup.detect(true).unwrap();
        assert_eq!(doc.programs.len(), 1, "restart change is pending: {doc:?}");
        assert_eq!(doc.programs[0].program, "p");
        let _ = sup.shutdown_all();
    }

    // -- ad-hoc registration (run-daemon-first sections 3/4) ----------------

    /// A bare supervisor (no registered apps) with a private app_dir/log_dir
    /// and a running supervision loop, for ad-hoc tests.
    fn adhoc_harness(tag: &str) -> (Arc<Supervisor>, PathBuf, std::thread::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("ak-test-adhoc-{}-{}", unique_tag(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\nmonitor_interval = 0.05\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        let sup2 = Arc::clone(&sup);
        let handle = std::thread::Builder::new()
            .name("adhoc-supervisor".into())
            .spawn(move || {
                sup2.run();
            })
            .unwrap();
        (sup, dir, handle)
    }

    fn stop_adhoc(sup: &Supervisor, handle: std::thread::JoinHandle<()>) {
        sup.request_shutdown();
        handle.join().unwrap();
    }

    fn spec_for(command: &str, args: &[&str]) -> AdhocSpec {
        AdhocSpec {
            name: None,
            command: PathBuf::from(command),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: Default::default(),
            work_dir: None,
            desc: None,
            restart: None,
            restart_backoff: None,
            health_check: None,
            register_only: false,
            force: false,
        }
    }

    /// The blocking `sleep` binary used by ad-hoc specs.
    fn sleep_bin() -> PathBuf {
        #[cfg(unix)]
        {
            PathBuf::from("/bin/sleep")
        }
        #[cfg(windows)]
        {
            PathBuf::from("C:\\Windows\\System32\\ping.exe")
        }
    }

    fn adhoc_up(
        sup: &Supervisor,
        spec: AdhocSpec,
    ) -> std::result::Result<AdhocUpResult, AdhocUpError> {
        sup.cmd_adhoc_up(&spec)
    }

    fn adhoc_commit(sup: &Supervisor, name: &str) -> Result<AdhocCommitResult> {
        sup.cmd_adhoc_commit(name)
    }

    /// 3.1: a staged entry carries the rendered text, target and placeholder
    /// paths and its resolved definition.
    #[test]
    fn staged_app_records_definition_and_paths() {
        let (sup, dir, h) = adhoc_harness("stage");
        let spec = AdhocSpec {
            name: Some("web".into()),
            command: sleep_bin(),
            args: vec!["30".into()],
            ..spec_for("/bin/sleep", &[])
        };
        let up = adhoc_up(&sup, spec).unwrap();
        assert_eq!(up.app, "web");
        assert_eq!(up.program, "web");
        assert!(up.pid.is_some(), "spawned");
        {
            let st = sup.state.lock().unwrap();
            let s = st.staged.get("web").expect("staged entry");
            assert_eq!(s.app, "web");
            assert_eq!(s.programs, vec!["web".to_string()]);
            assert!(!s.committed);
            assert!(s.text.contains("[program.web]"), "{}", s.text);
            assert_eq!(s.target, dir.join("app.d").join("adhoc").join("web.toml"));
            assert_eq!(
                s.placeholder,
                dir.join("app.d").join("adhoc").join("web.toml.pending")
            );
            assert!(s.placeholder.exists(), "placeholder staged");
            assert_eq!(s.resolved.programs[0].name, "web");
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.2: a staged program survives repeated detection passes and never
    /// shows up as pending.
    #[test]
    fn staged_program_survives_periodic_detection() {
        let (sup, dir, h) = adhoc_harness("survive");
        let spec = AdhocSpec {
            name: Some("web".into()),
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        adhoc_up(&sup, spec).unwrap();
        for _ in 0..4 {
            let doc = sup.detect(true).unwrap();
            assert!(
                doc.programs.is_empty(),
                "staged must not be pending: {doc:?}"
            );
            assert!(
                doc.apps_added.is_empty(),
                "staged must not be added: {doc:?}"
            );
            let st = sup.state.lock().unwrap();
            assert!(
                st.programs.contains_key("web"),
                "staged program survives detection"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3: validation failures do not spawn anything; a valid spec spawns and
    /// leaves the program in `Starting`.
    #[test]
    fn adhoc_up_validates_then_spawns() {
        let (sup, dir, h) = adhoc_harness("up");
        // Reserved name `all`.
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("all".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("reserved"), "{err}");
        assert_eq!(err.http_status(), 400);
        assert_eq!(err.phase(), "validation");
        assert!(
            sup.state.lock().unwrap().programs.is_empty(),
            "nothing spawned"
        );

        // Invalid charset.
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("bad name".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)));

        // A valid spec spawns; with the default 3s startsecs it is `Starting`.
        let up = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert!(up.pid.is_some());
        assert_eq!(
            sup.state.lock().unwrap().programs["web"].state(),
            ProgramState::Starting
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3/4.3: a program name owned by ANOTHER app is refused without
    /// spawning (control-plane spec: 名称冲突被拒绝 — 与其他应用冲突).
    #[test]
    fn adhoc_up_refuses_program_name_collision() {
        let (sup, dir, h) = adhoc_harness("collide");
        // A pre-existing app owns the program name `web`.
        let app_file = dir.join("existing.toml");
        std::fs::write(&app_file, "[program.web]\ncommand = 'sleep 30'\n").unwrap();
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        link_for_test(&app_file, &dir.join("app.d").join("existing.toml"));
        sup.bootstrap().unwrap();
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("already registered"), "{err}");
        assert!(
            err.to_string().contains("existing"),
            "names the owning app: {err}"
        );
        assert!(!sup.state.lock().unwrap().staged.contains_key("web"));
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.2: a same-name submission without `--force`
    /// is a 409 conflict with zero side effects — whether the app is running
    /// or registered-but-stopped.
    #[test]
    fn adhoc_up_refuses_existing_app_without_force() {
        let (sup, dir, h) = adhoc_harness("conflict");
        let spec = || AdhocSpec {
            name: Some("web".into()),
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        // Registered AND running.
        let first = adhoc_up(&sup, spec()).unwrap();
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let before = std::fs::read_to_string(&record).unwrap();

        let err = adhoc_up(&sup, spec()).unwrap_err();
        assert!(matches!(err, AdhocUpError::Conflict(_)), "{err:?}");
        assert_eq!(err.http_status(), 409);
        assert_eq!(err.phase(), "conflict");
        assert!(err.to_string().contains("web"), "names the app: {err}");
        assert!(
            err.to_string().contains("--force"),
            "offers the escape: {err}"
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "record untouched"
        );
        assert_eq!(
            sup.state.lock().unwrap().programs["web"].pid(),
            Some(pid),
            "running process untouched"
        );

        // Registered but not running: still a conflict, still no new process.
        let _ = sup.cmd_stop("web");
        assert!(sup.state.lock().unwrap().programs["web"].pid().is_none());
        let err = adhoc_up(&sup, spec()).unwrap_err();
        assert!(matches!(err, AdhocUpError::Conflict(_)), "{err:?}");
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "record untouched"
        );
        assert!(
            sup.state.lock().unwrap().programs["web"].pid().is_none(),
            "no process is started"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.2: `--restart=no` does not exempt a same-name
    /// submission from the refusal, and neither does an identical command line.
    #[test]
    fn adhoc_up_refuses_existing_app_register_only_and_identical() {
        let (sup, dir, h) = adhoc_harness("conflict-no");
        let register_only = AdhocSpec {
            name: Some("web".into()),
            restart: Some(crate::config::RestartPolicy::No),
            register_only: true,
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        adhoc_up(&sup, register_only).unwrap();
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let before = std::fs::read_to_string(&record).unwrap();
        // Same definition again: no "idempotent success with the old pid".
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                register_only: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Conflict(_)), "{err:?}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), before);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.4/D6: `--force` with byte-identical content is
    /// a true no-op — no write (bytes and mtime unchanged), no stop, no spawn,
    /// same pid, `unchanged = true`.
    #[test]
    fn adhoc_force_identical_is_a_no_op() {
        let (sup, dir, h) = adhoc_harness("force-idem");
        let spec = |force: bool| AdhocSpec {
            name: Some("web".into()),
            force,
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        let first = adhoc_up(&sup, spec(false)).unwrap();
        assert!(!first.unchanged && !first.residual);
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        assert!(record.exists());
        let before_text = std::fs::read_to_string(&record).unwrap();
        let before_mtime = std::fs::metadata(&record).unwrap().modified().unwrap();

        let again = adhoc_up(&sup, spec(true)).unwrap();
        assert!(again.unchanged, "identical content is a no-op: {again:?}");
        assert!(!again.landed, "nothing landed: {again:?}");
        assert!(!again.residual, "not the residual path");
        assert_eq!(again.pid, Some(pid), "no restart, same pid");
        assert_eq!(again.app, "web");
        // Bytes, mtime, placeholder and process are all untouched.
        assert_eq!(std::fs::read_to_string(&record).unwrap(), before_text);
        assert_eq!(
            std::fs::metadata(&record).unwrap().modified().unwrap(),
            before_mtime,
            "mtime unchanged"
        );
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.staged.contains_key("web"),
                "no staged entry for a landed app"
            );
            assert_eq!(st.programs["web"].pid(), Some(pid));
        }

        // Not running + identical: still nothing is started.
        let _ = sup.cmd_stop("web");
        let stopped = adhoc_up(&sup, spec(true)).unwrap();
        assert!(stopped.unchanged, "{stopped:?}");
        assert_eq!(stopped.pid, None, "no process is started");
        assert!(
            sup.state.lock().unwrap().programs["web"].pid().is_none(),
            "an unchanged force run never starts the app"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.5/D7: `--force` with DIFFERENT content lands
    /// the new record atomically, stops the old process and starts the new
    /// definition (`landed = true`, new pid).
    #[test]
    fn adhoc_force_changed_relaunches() {
        let (sup, dir, h) = adhoc_harness("force-regen");
        let first = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid1 = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let text1 = std::fs::read_to_string(&record).unwrap();
        assert!(text1.contains("30"), "{text1}");

        let again = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["60"])
            },
        )
        .unwrap();
        assert!(!again.unchanged && !again.residual, "{again:?}");
        assert!(again.landed, "the record is on disk: {again:?}");
        let pid2 = again.pid.expect("respawned");
        assert_ne!(pid2, pid1, "changed content restarts the process");
        // The record was rewritten in place; no placeholder residue.
        let text2 = std::fs::read_to_string(&record).unwrap();
        assert!(text2.contains("60") && !text2.contains("\"30\""), "{text2}");
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].pid(), Some(pid2));
            assert!(
                !st.staged.contains_key("web"),
                "the force path stages nothing"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2.6: `--force` keeps the byte comparison — a desc-only difference is
    /// still "different content", so the record is rewritten and the process
    /// stopped/restarted.
    #[test]
    fn adhoc_force_desc_only_change_relaunches() {
        let (sup, dir, h) = adhoc_harness("force-desc");
        let spec = |force: bool, desc: &str| AdhocSpec {
            name: Some("web".into()),
            desc: Some(desc.to_string()),
            force,
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        let first = adhoc_up(&sup, spec(false, "old desc")).unwrap();
        let pid1 = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let text1 = std::fs::read_to_string(&record).unwrap();
        assert!(text1.contains("desc = \"old desc\""), "{text1}");
        assert!(
            !text1.contains("[app]"),
            "run records carry no [app]: {text1}"
        );

        let again = adhoc_up(&sup, spec(true, "new desc")).unwrap();
        assert!(!again.unchanged && !again.residual, "{again:?}");
        assert!(again.landed, "a desc-only edit still rewrites: {again:?}");
        let pid2 = again.pid.expect("respawned");
        assert_ne!(pid2, pid1, "desc-only change restarts the process");
        let text2 = std::fs::read_to_string(&record).unwrap();
        assert!(text2.contains("desc = \"new desc\""), "{text2}");
        assert!(!text2.contains("old desc"), "{text2}");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].pid(), Some(pid2));
            assert_eq!(
                st.programs["web"].def.desc.as_deref(),
                Some("new desc"),
                "the live definition carries the new description"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.5/D8: `--force --restart=no` with different
    /// content rewrites the record, stops the old process and starts nothing.
    #[test]
    fn adhoc_force_restart_no_stops_without_spawning() {
        let (sup, dir, h) = adhoc_harness("force-no");
        let first = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");

        let again = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                restart: Some(crate::config::RestartPolicy::No),
                register_only: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["60"])
            },
        )
        .unwrap();
        assert!(again.landed && !again.unchanged, "{again:?}");
        assert_eq!(again.pid, None, "register-only spawns nothing");
        let text = std::fs::read_to_string(&record).unwrap();
        assert!(text.contains("60"), "{text}");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["web"].state(),
                ProgramState::Stopped,
                "the old process was stopped and no new one started"
            );
            assert!(st.programs["web"].pid().is_none(), "old pid released");
        }
        // The old process is really gone (its /proc entry disappears).
        #[cfg(target_os = "linux")]
        {
            assert!(
                !std::path::Path::new(&format!("/proc/{pid}")).exists(),
                "old process {pid} is stopped"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.6/D8: `--force` does not bypass a program name
    /// owned by ANOTHER app — still a validation error, nothing written.
    #[test]
    fn adhoc_force_does_not_bypass_cross_app_collision() {
        let (sup, dir, h) = adhoc_harness("force-collide");
        let app_file = dir.join("existing.toml");
        std::fs::write(&app_file, "[program.web]\ncommand = 'sleep 30'\n").unwrap();
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        link_for_test(&app_file, &dir.join("app.d").join("existing.toml"));
        sup.bootstrap().unwrap();
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)), "{err:?}");
        assert_eq!(err.http_status(), 400);
        assert!(err.to_string().contains("duplicated between"), "{err}");
        assert!(
            !dir.join("app.d").join("adhoc").join("web.toml").exists(),
            "nothing was written"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.3/D4: `--force` still refuses to clobber a
    /// record that is a link to an external deployment config.
    #[test]
    fn adhoc_force_refuses_external_registration() {
        let (sup, dir, h) = adhoc_harness("force-external");
        let outside = dir.join("outside.toml");
        let outside_text = "[program.web]\ncommand = 'sleep 5'\n";
        std::fs::write(&outside, outside_text).unwrap();
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        // The external registration sits at the app_dir TOP LEVEL — exactly
        // the record the partitioned `--force` must refuse (add-compose-up D1).
        link_for_test(&outside, &dir.join("app.d").join("web.toml"));

        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("web"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            outside_text,
            "the external config is untouched"
        );
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.2: a DANGLING symlink record still counts as
    /// "registered" (lstat, not stat). Without `--force` it is a conflict and
    /// the link survives; with `--force` the unguardable link is refused by
    /// `guard_scaffold_overwrite` and stays untouched.
    #[test]
    #[cfg(unix)]
    fn adhoc_up_treats_dangling_link_as_existing() {
        let (sup, dir, h) = adhoc_harness("dangling");
        let app_dir = dir.join("app.d");
        std::fs::create_dir_all(&app_dir).unwrap();
        let link = app_dir.join("web.toml");
        let missing = dir.join("gone.toml");
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        assert!(!link.exists(), "the link must dangle (target is missing)");
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "the record itself is present"
        );

        // Default path: a conflict, zero side effects, the dangling link stays.
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Conflict(_)), "{err:?}");
        assert_eq!(err.http_status(), 409);
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "the dangling link was not replaced"
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), missing);
        assert!(!app_dir.join("web.toml.pending").exists());
        assert!(
            sup.state.lock().unwrap().programs.is_empty(),
            "nothing spawned"
        );

        // `--force`: the link cannot be resolved, so the guard refuses it.
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("web"), "{err}");
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "the dangling link is untouched"
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), missing);
        assert!(!app_dir.join("web.toml.pending").exists());
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.3: a validation failure on the `--force` path
    /// keeps the existing record and process exactly as they were.
    #[test]
    fn adhoc_force_invalid_definition_keeps_existing() {
        let (sup, dir, h) = adhoc_harness("force-invalid");
        let first = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let before = std::fs::read_to_string(&record).unwrap();

        // A definition whose rendered config fails validation (negative
        // restart_backoff) is refused during `render_adhoc`, before any write
        // or stop.
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                restart_backoff: Some(-1.0),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("restart_backoff"),
            "the validation error names the field: {err}"
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "record untouched"
        );
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        assert_eq!(
            sup.state.lock().unwrap().programs["web"].pid(),
            Some(pid),
            "the running process is untouched"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// refuse-run-existing-app 2.2: the existence check runs BEFORE rendering,
    /// so a same-name submission is a conflict even when its definition would
    /// fail validation — the existing record and process stay untouched.
    #[test]
    fn adhoc_up_conflict_precedes_definition_validation() {
        let (sup, dir, h) = adhoc_harness("upsert-invalid");
        let first = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "web").unwrap();
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        let before = std::fs::read_to_string(&record).unwrap();

        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                restart_backoff: Some(-1.0),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Conflict(_)), "{err:?}");
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "record untouched"
        );
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        assert_eq!(
            sup.state.lock().unwrap().programs["web"].pid(),
            Some(pid),
            "the running process is untouched"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4: commit renames the placeholder onto the record, clears the staged
    /// entry and registers the app.
    #[test]
    fn adhoc_commit_persists_and_clears_staged() {
        let (sup, dir, h) = adhoc_harness("commit");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let out = adhoc_commit(&sup, "web").unwrap();
        assert!(!out.partial && !out.unchanged);
        assert_eq!(out.app, "web");
        assert_eq!(
            out.config_path,
            dir.join("app.d")
                .join("adhoc")
                .join("web.toml")
                .display()
                .to_string()
        );
        assert!(out.pid.is_some());
        assert!(
            !dir.join("app.d")
                .join("adhoc")
                .join("web.toml.pending")
                .exists()
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.staged.contains_key("web"), "staged cleared");
            assert!(
                !st.apps.iter().any(|a| a.name == "web"),
                "a run product is a standalone program, never an app record"
            );
            assert!(
                st.programs
                    .get("web")
                    .is_some_and(|p| p.def.is_standalone()),
                "the program is loaded as standalone"
            );
        }
        let (config, _) = DaemonConfig::load_or_default(&dir.join("daemon.toml")).unwrap();
        let listed = registry::list(&config, &dir).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "web");
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.5: abort stops the program, removes it and deletes every file.
    #[test]
    fn adhoc_abort_removes_process_and_files() {
        let (sup, dir, h) = adhoc_harness("abort");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        sup.cmd_adhoc_abort("web").unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.programs.contains_key("web"), "program removed");
            assert!(!st.staged.contains_key("web"), "staged cleared");
        }
        let app_dir = dir.join("app.d");
        if app_dir.exists() {
            // The run staging lazily created the (now empty) adhoc area; no
            // record or placeholder may survive the abort.
            let residue: Vec<_> = std::fs::read_dir(&app_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .flat_map(|e| {
                    if e.path().is_dir() {
                        std::fs::read_dir(e.path())
                            .unwrap()
                            .filter_map(|x| x.ok())
                            .map(|x| x.path())
                            .collect::<Vec<_>>()
                    } else {
                        vec![e.path()]
                    }
                })
                .collect();
            assert!(residue.is_empty(), "no residue after abort: {residue:?}");
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.6: `--restart=no` registers without spawning (pid = null).
    #[test]
    fn adhoc_register_only_skips_spawn() {
        let (sup, dir, h) = adhoc_harness("regonly");
        let up = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                restart: Some(crate::config::RestartPolicy::No),
                register_only: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert_eq!(up.pid, None, "register-only leaves pid null");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["web"].state(),
                ProgramState::Stopped,
                "no spawn"
            );
        }
        let out = adhoc_commit(&sup, "web").unwrap();
        assert_eq!(out.pid, None);
        assert!(
            dir.join("app.d").join("adhoc").join("web.toml").exists(),
            "record written"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.7: a residual (staged, uncommitted) same-name app reports residual
    /// instead of restarting; a fresh name reports residual = false.
    #[test]
    fn adhoc_up_reports_residual_state() {
        let (sup, dir, h) = adhoc_harness("residual");
        let first = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert!(!first.residual);
        let pid = first.pid;
        // Second identical run: the staged entry is still there → residual.
        let second = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert!(second.residual, "same-name staged app is residual");
        assert_eq!(second.pid, pid, "no restart, same pid");
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- run naming: stem, suffix advancement, occupancy (D4/D5) -------------

    /// 3.1/D4: a missing `--id` registers under the command's file stem;
    /// a taken stem advances to `<stem>-1` without touching the existing record
    /// or process, and the result marks the automatic name (D8).
    #[test]
    fn adhoc_default_name_uses_stem_then_advances() {
        let (sup, dir, h) = adhoc_harness("auto-name");
        let spec = || AdhocSpec {
            name: None,
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        let first = adhoc_up(&sup, spec()).unwrap();
        assert_eq!(first.app, "sleep", "stem of the command");
        assert_eq!(first.program, "sleep");
        assert!(first.standalone, "a run product is standalone");
        assert!(!first.auto_named, "the stem was free");
        let pid = first.pid.expect("spawned");
        adhoc_commit(&sup, "sleep").unwrap();
        assert!(dir.join("app.d").join("adhoc").join("sleep.toml").exists());

        let second = adhoc_up(&sup, spec()).unwrap();
        assert_eq!(second.app, "sleep-1", "suffix starts at 1");
        assert!(second.auto_named, "the name was advanced");
        assert!(second.standalone);
        assert!(
            dir.join("app.d")
                .join("adhoc")
                .join("sleep-1.toml.pending")
                .exists(),
            "the new name stages into adhoc/"
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["sleep"].pid(),
                Some(pid),
                "the existing process is untouched"
            );
            assert!(!st.apps.iter().any(|a| a.name.starts_with("sleep")));
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.1/D4: the next default name is `max(k) + 1` — a free lower number is
    /// never filled (`sleep` and `sleep-2` exist → `sleep-3`).
    #[test]
    fn adhoc_default_name_does_not_fill_gaps() {
        let (sup, dir, h) = adhoc_harness("auto-gap");
        std::fs::create_dir_all(dir.join("app.d").join("adhoc")).unwrap();
        for name in ["sleep", "sleep-2"] {
            std::fs::write(
                dir.join("app.d").join("adhoc").join(format!("{name}.toml")),
                format!(
                    "[program.{name}]\ncommand = {:?}\nargs = ['30']
                     restart = 'no'
                     startsecs = 0.0
",
                    sleep_bin()
                ),
            )
            .unwrap();
        }
        sup.bootstrap().unwrap();
        let up = adhoc_up(
            &sup,
            AdhocSpec {
                name: None,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert_eq!(up.app, "sleep-3", "max existing suffix + 1");
        assert!(up.auto_named);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.2: a top-level compose record occupies the name, so the default
    /// name advances instead of colliding with the app.
    #[test]
    fn adhoc_default_name_skips_top_level_record() {
        let (sup, dir, h) = adhoc_harness("auto-top");
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::write(
            dir.join("app.d").join("sleep.toml"),
            "[program.sleep]\ncommand = 'sleep 30'\nrestart = 'no'\n",
        )
        .unwrap();
        sup.bootstrap().unwrap();
        let up = adhoc_up(
            &sup,
            AdhocSpec {
                name: None,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert_eq!(up.app, "sleep-1");
        assert!(up.auto_named);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3/D5: `--force` only overwrites `adhoc/` run products. A top-level
    /// compose record is refused with a targeted message; nothing is written
    /// under `adhoc/` and no process starts.
    #[test]
    fn adhoc_force_refuses_a_top_level_record() {
        let (sup, dir, h) = adhoc_harness("force-top");
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        let record = dir.join("app.d").join("web.toml");
        std::fs::write(&record, "[program.web]\ncommand = 'sleep 30'\n").unwrap();
        sup.bootstrap().unwrap();
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)), "{err:?}");
        assert_eq!(err.http_status(), 400);
        let text = err.to_string();
        assert!(text.contains("app_dir top level"), "{text}");
        assert!(text.contains("only covers the run products"), "{text}");
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            "[program.web]\ncommand = 'sleep 30'\n",
            "the top-level record is untouched"
        );
        assert!(
            !dir.join("app.d").join("adhoc").join("web.toml").exists(),
            "nothing is staged under adhoc/"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3/D5: a hand-written `adhoc/` record (no scaffold header) is never
    /// clobbered by `--force`, even when the rendered text would match.
    #[test]
    fn adhoc_force_refuses_a_hand_written_record() {
        let (sup, dir, h) = adhoc_harness("force-manual");
        let record = dir.join("app.d").join("adhoc").join("web.toml");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let manual = "[program.web]\ncommand = '/bin/sleep'\nargs = ['30']\n";
        std::fs::write(&record, manual).unwrap();
        sup.bootstrap().unwrap();
        let err = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                force: true,
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap_err();
        assert!(matches!(err, AdhocUpError::Validation(_)), "{err:?}");
        assert_eq!(err.http_status(), 400);
        assert!(
            err.to_string().contains("was not generated by `ak run`"),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            manual,
            "the hand-written record is untouched"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.1: explicit names are validated as program names — `/`, empty,
    /// reserved `all` and characters outside the name set are all refused
    /// before anything is staged or spawned.
    #[test]
    fn adhoc_explicit_name_matrix_is_rejected() {
        let (sup, dir, h) = adhoc_harness("name-matrix");
        for bad in ["a/b", "", "all", "my.tool", "/api"] {
            let err = adhoc_up(
                &sup,
                AdhocSpec {
                    name: Some(bad.into()),
                    ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
                },
            )
            .unwrap_err();
            assert!(
                matches!(err, AdhocUpError::Validation(_)),
                "{bad:?} must be a validation error: {err:?}"
            );
            assert_eq!(err.http_status(), 400, "{bad:?}");
        }
        assert!(
            sup.state.lock().unwrap().programs.is_empty(),
            "nothing was spawned"
        );
        assert!(
            !dir.join("app.d").join("adhoc").exists(),
            "nothing was written"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4/D6: removing a standalone program clears the pending entry and the
    /// user-stop record along with the runtime program, and reports
    /// `standalone: true` with the `adhoc/` record path.
    #[test]
    fn remove_standalone_cleans_pending_and_user_stop() {
        let dir = std::env::temp_dir().join(format!("ak-test-standalone-clean-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d").join("adhoc")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let record = dir.join("app.d").join("adhoc").join("agent.toml");
        std::fs::write(&record, "[program.agent]\ncommand = 'true'\n").unwrap();
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        // A pending change and a user-stop record both name the program.
        {
            let mut st = sup.state.lock().unwrap();
            st.pending.programs.push(PendingProgram {
                app: "agent".into(),
                program: "agent".into(),
                running: false,
            });
            st.user_stopped.insert("agent".into());
        }
        let outcome = sup.cmd_remove("agent", true).expect("standalone removal");
        assert!(outcome.standalone, "the result is a standalone removal");
        assert!(!outcome.already_unregistered);
        assert_eq!(outcome.app, "agent", "the record name is the program name");
        assert_eq!(outcome.config_path, record.display().to_string());
        assert!(!record.exists(), "the adhoc record is deleted");
        let st = sup.state.lock().unwrap();
        assert!(st.programs.is_empty(), "program dropped");
        assert!(st.apps.is_empty(), "no app record is created or left");
        assert!(st.pending.programs.is_empty(), "pending cleared");
        assert!(st.user_stopped.is_empty(), "user-stop record cleared");
        drop(st);
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4/D6: the two removal namespaces do not cross — a standalone name
    /// through the app endpoint is a 404, and an app-owned program through the
    /// program endpoint is a 400.
    #[test]
    fn remove_namespaces_do_not_cross() {
        let (sup, dir, _files) = setup_apps(
            "remove-cross",
            &[(
                "web",
                "[app]\nrestart = \"no\"\n\n[program.api]\ncommand = 'sleep 30'\n\
                 startsecs = 0.0\n",
            )],
        );
        let err = sup.cmd_remove("web", true).unwrap_err();
        assert!(
            matches!(err, RemoveError::NotStandalone(_)),
            "an app is not a standalone program: {err:?}"
        );
        assert_eq!(err.http_status(), 400);
        assert!(dir.join("app.d/web.toml").exists(), "record untouched");

        let err = sup.cmd_remove("api", true).unwrap_err();
        assert!(
            matches!(err, RemoveError::NotStandalone(_)),
            "an app-owned program is refused: {err:?}"
        );
        assert_eq!(err.http_status(), 400);
        assert!(err.to_string().contains("compose declaration"), "{err}");

        let err = sup.cmd_remove("ghost", false).unwrap_err();
        assert!(matches!(err, RemoveError::UnknownApp(_)), "{err:?}");
        assert_eq!(err.http_status(), 404);
        let _ = sup.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4: a standalone record deleted by hand still removes cleanly
    /// (`already_unregistered`, runtime state dropped).
    #[test]
    fn remove_standalone_after_hand_deleted_record_succeeds() {
        let (sup, dir, h) = adhoc_harness("standalone-hand");
        let spec = AdhocSpec {
            name: Some("agent".into()),
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        adhoc_up(&sup, spec).unwrap();
        adhoc_commit(&sup, "agent").unwrap();
        // Stop it so the liveness guard allows the removal.
        sup.cmd_stop("agent").unwrap();
        let record = dir.join("app.d").join("adhoc").join("agent.toml");
        std::fs::remove_file(&record).unwrap();
        let outcome = sup.cmd_remove("agent", true).expect("removal succeeds");
        assert!(outcome.standalone);
        assert!(outcome.already_unregistered, "the record was already gone");
        assert!(!record.exists());
        assert!(!sup.state.lock().unwrap().programs.contains_key("agent"));
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.7: every run path — fresh, forced overwrite, residual and
    /// register-only — leaves the app namespace alone: no top-level record, no
    /// AppRecord, no app name. Only compose products become apps.
    #[test]
    fn run_never_creates_an_app() {
        let (sup, dir, h) = adhoc_harness("run-appless");
        let run = |name: &str, force: bool, register_only: bool, secs: &str| AdhocSpec {
            name: Some(name.to_string()),
            force,
            register_only,
            ..spec_for(sleep_bin().to_str().unwrap(), &[secs])
        };
        // Fresh run: stages, then commits into `adhoc/`.
        adhoc_up(&sup, run("web", false, false, "30")).unwrap();
        adhoc_commit(&sup, "web").unwrap();
        // Forced overwrite of the run record: still a standalone program.
        let forced = adhoc_up(&sup, run("web", true, false, "31")).unwrap();
        assert!(forced.landed, "the overwrite landed");
        assert!(forced.standalone);
        // Residual path: a second name staged but never committed.
        let residual = adhoc_up(&sup, run("worker", false, false, "30")).unwrap();
        assert!(!residual.residual);
        // Register-only: no process, still a standalone record.
        let register_only = adhoc_up(&sup, run("ghost", false, true, "30")).unwrap();
        assert!(register_only.pid.is_none(), "register-only never spawns");

        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.apps
                    .iter()
                    .any(|a| ["web", "worker", "ghost"].contains(&&*a.name)),
                "run never registers an app: {:?}",
                st.apps.iter().map(|a| &a.name).collect::<Vec<_>>()
            );
            for name in ["web", "worker", "ghost"] {
                let p = st.programs.get(name).expect("program loaded");
                assert!(p.def.is_standalone(), "{name} is standalone");
                assert_eq!(p.def.owner(), None, "{name} has no app owner");
            }
        }
        assert!(
            !dir.join("app.d").join("web.toml").exists(),
            "nothing is written at the app_dir top level"
        );
        assert!(
            dir.join("app.d").join("adhoc").join("web.toml").exists(),
            "the run product lives under adhoc/"
        );
        // No app name is produced anywhere in the registry listing.
        let (config, _) = DaemonConfig::load_or_default(&dir.join("daemon.toml")).unwrap();
        let listed = registry::list(&config, &dir).unwrap();
        assert!(
            !listed.is_empty() && listed.iter().all(|l| l.standalone),
            "every run product is classified standalone"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4.3: the estimate is startsecs without a health check and
    /// startsecs + start_period + interval × retries with one.
    #[test]
    fn startup_estimate_formula() {
        let (sup, dir, h) = adhoc_harness("estimate");
        let no_health = crate::config::resolve_app(
            "demo",
            Path::new("x.toml"),
            &toml::from_str("[program.p]\ncommand='x'\nstartsecs = 2.5\n").unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(sup.startup_estimate_secs(&no_health), 2.5);
        let health = crate::config::resolve_app(
            "demo",
            Path::new("x.toml"),
            &toml::from_str(
                "[program.p]\ncommand='x'\nstartsecs = 2.0\nhealth_check='true'\n\
                 health_start_period = 4.0\nhealth_interval = 3.0\nhealth_retries = 5\n",
            )
            .unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(sup.startup_estimate_secs(&health), 2.0 + 4.0 + 3.0 * 5.0);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4.2: the wait succeeds once the program is Running (no health check
    /// confirms at spawn), fails fast when it exits inside startsecs, and
    /// times out when the estimate elapses.
    #[test]
    fn wait_startup_success_and_failure_paths() {
        let (sup, dir, h) = adhoc_harness("wait");
        // Success: sleep 30 with a short startsecs.
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("ok".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        // The harness's default startsecs is 3.0; the program stays alive.
        match wait_startup(&sup, "ok", Duration::from_secs(10)) {
            StartupOutcome::Started { pid } => assert!(pid.is_some()),
            other => panic!("expected Started, got {other:?}"),
        }

        // Failure: a command that exits immediately.
        #[cfg(unix)]
        let (cmd, args) = ("/bin/sh", vec!["-c", "exit 3"]);
        #[cfg(windows)]
        let (cmd, args) = ("cmd", vec!["/c", "exit 3"]);
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("bad".into()),
                restart: Some(crate::config::RestartPolicy::No),
                ..spec_for(cmd, &args)
            },
        )
        .unwrap();
        match wait_startup(&sup, "bad", Duration::from_secs(10)) {
            StartupOutcome::Failed { phase, reason } => {
                assert_eq!(phase, "startup");
                assert!(!reason.is_empty(), "{reason}");
            }
            other => panic!("expected Failed, got {other:?}"),
        }

        // Timeout: a program that never reaches Running (huge startsecs).
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("slow".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        // Force a long startsecs on the running definition is not possible via
        // the spec, so use a zero-length estimate to exercise the timeout arm.
        match wait_startup(&sup, "slow", Duration::from_millis(0)) {
            StartupOutcome::TimedOut { .. } => {}
            other => panic!("expected TimedOut, got {other:?}"),
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4.4: after a failed startup judgement the abort cleanup leaves no file
    /// behind and no program in state.
    #[test]
    fn failed_startup_then_abort_leaves_no_residue() {
        let (sup, dir, h) = adhoc_harness("failclean");
        #[cfg(unix)]
        let (cmd, args) = ("/bin/sh", vec!["-c", "exit 3"]);
        #[cfg(windows)]
        let (cmd, args) = ("cmd", vec!["/c", "exit 3"]);
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("bad".into()),
                restart: Some(crate::config::RestartPolicy::No),
                ..spec_for(cmd, &args)
            },
        )
        .unwrap();
        let outcome = wait_startup(&sup, "bad", Duration::from_secs(10));
        assert!(
            matches!(outcome, StartupOutcome::Failed { .. }),
            "{outcome:?}"
        );
        sup.cmd_adhoc_abort("bad").unwrap();
        let app_dir = dir.join("app.d");
        if app_dir.exists() {
            let residue: Vec<_> = std::fs::read_dir(&app_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .flat_map(|e| {
                    if e.path().is_dir() {
                        std::fs::read_dir(e.path())
                            .unwrap()
                            .filter_map(|x| x.ok())
                            .map(|x| x.path())
                            .collect::<Vec<_>>()
                    } else {
                        vec![e.path()]
                    }
                })
                .collect();
            assert!(
                residue.is_empty(),
                "no .toml or .pending residue: {residue:?}"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4/D4: a commit whose rename keeps failing reports a partial failure,
    /// keeps the process running, keeps the staged entry, and returns the full
    /// config text for manual landing. (unix, non-root)
    #[test]
    #[cfg(unix)]
    fn adhoc_commit_partial_failure_keeps_process() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let (sup, dir, h) = adhoc_harness("partial");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = sup.state.lock().unwrap().programs["web"].pid();
        assert!(pid.is_some());
        // Make the record area read-only so the rename cannot complete (the
        // run record and its placeholder both live in app_dir/adhoc/).
        let app_dir = dir.join("app.d").join("adhoc");
        std::fs::set_permissions(&app_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let out = adhoc_commit(&sup, "web").unwrap();
        std::fs::set_permissions(&app_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(out.partial, "rename failure is a partial failure: {out:?}");
        assert!(!out.partial_reason.is_empty(), "{out:?}");
        assert!(out.config_text.contains("[program.web]"), "config returned");
        assert_eq!(out.pid, pid, "process kept running");
        {
            let st = sup.state.lock().unwrap();
            assert!(st.staged.contains_key("web"), "staged kept for retry");
            assert!(st.programs.contains_key("web"), "program kept running");
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D4: after a partial failure, committing again (once the IO recovers)
    /// lands the record while reusing the already-running process (pid
    /// unchanged).
    #[test]
    #[cfg(unix)]
    fn adhoc_residual_commit_reuses_process() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let (sup, dir, h) = adhoc_harness("residual-commit");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = sup.state.lock().unwrap().programs["web"].pid();
        // The run record and its placeholder both live in app_dir/adhoc/ —
        // that is the directory whose write access the rename needs.
        let app_dir = dir.join("app.d").join("adhoc");
        std::fs::set_permissions(&app_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let partial = adhoc_commit(&sup, "web").unwrap();
        assert!(partial.partial);
        // IO recovers; a fresh run reports residual, and committing lands it.
        std::fs::set_permissions(&app_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let again = adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        assert!(again.residual, "residual reported after a partial failure");
        assert_eq!(again.pid, pid, "no restart while residual");
        let done = adhoc_commit(&sup, "web").unwrap();
        assert!(!done.partial, "second commit lands");
        assert_eq!(done.pid, pid, "process reused");
        assert!(dir.join("app.d").join("adhoc").join("web.toml").exists());
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D1/shutdown: a staged (uncommitted) program is stopped by shutdown_all
    /// even though its app is not yet in `st.apps` — no orphaned child.
    #[test]
    fn shutdown_stops_staged_program() {
        let (sup, dir, h) = adhoc_harness("shutdown-staged");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = sup.state.lock().unwrap().programs["web"].pid().unwrap();
        // Shutdown: the loop exits and shutdown_all runs.
        sup.request_shutdown();
        h.join().unwrap();
        let st = sup.state.lock().unwrap();
        assert_eq!(
            st.programs["web"].state(),
            ProgramState::Stopped,
            "staged program stopped at shutdown"
        );
        assert!(st.programs["web"].pid().is_none(), "child reaped");
        drop(st);
        #[cfg(unix)]
        {
            // The child is gone (kill(pid, 0) fails with ESRCH).
            let alive = unsafe { libc::kill(pid as i32, 0) } == 0;
            assert!(!alive, "no orphaned child {pid}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// handle-daemon-quit-signal 1.3: the stop-signal path only raises the
    /// existing shutdown intent, so repeated deliveries are idempotent — the
    /// loop runs `shutdown_all` once, every program is stopped once, and a
    /// second request while the graceful stop is in flight neither restarts
    /// the stop nor shortens a program's `stop_timeout`.
    #[test]
    fn repeated_shutdown_requests_are_idempotent() {
        let (sup, dir, h) = adhoc_harness("shutdown-idempotent");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("slow".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        let pid = sup.state.lock().unwrap().programs["slow"].pid().unwrap();
        // First request: the loop leaves its tick and begins shutdown_all.
        sup.request_shutdown();
        // A second and third delivery during the graceful stop (what a
        // repeated TERM/QUIT does) must be a no-op intent.
        sup.request_shutdown();
        sup.request_shutdown();
        h.join().unwrap();
        let st = sup.state.lock().unwrap();
        assert_eq!(st.programs["slow"].state(), ProgramState::Stopped);
        assert_eq!(
            st.programs["slow"].pid(),
            None,
            "the child is reaped exactly as the single-stop path does"
        );
        #[cfg(target_os = "linux")]
        {
            // The reaped child is gone: no /proc entry for it.
            let _ = pid;
            assert!(
                !std::path::Path::new(&format!("/proc/{pid}")).exists(),
                "no orphaned child {pid}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// handle-daemon-quit-signal 1.3: shutdown keeps the established reverse
    /// stop order (highest priority app first) and reaps every child; the
    /// signal path adds no second stop algorithm. The programs record their
    /// own TERM handling into a marker file so the observed order is real.
    #[test]
    #[cfg(unix)]
    fn shutdown_stops_in_reverse_priority_order() {
        let dir = std::env::temp_dir().join(format!("ak-test-shutdown-order-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let cfg_path = dir.join("daemon.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[daemon]\nlog_dir = {:?}\nstate_dir = {:?}\n",
                dir.join("logs").to_string_lossy(),
                dir.join("state").to_string_lossy(),
            ),
        )
        .unwrap();
        let marker = dir.join("stop-order.txt");
        // `sh` traps TERM itself and appends its app name before exiting:
        // the file's line order is the real stop order.
        let program = |app: &str, priority: i32| {
            format!(
                "[app]\npriority = {priority}\nrestart = 'always'\n\n[program.{app}]\n\
                 command = 'sh'\nargs = ['-c', 'trap \"echo {app} >> {}; exit 0\" TERM; \
                 while :; do sleep 0.05; done']\nstartsecs = 0.2\n",
                marker.display()
            )
        };
        for (app, priority) in [("alpha", 10), ("beta", 0)] {
            let file = dir.join(format!("{app}.toml"));
            std::fs::write(&file, program(app, priority)).unwrap();
            link_for_test(&file, &dir.join("app.d").join(format!("{app}.toml")));
        }
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        let sup: Arc<Supervisor> = Supervisor::new(config, &dir).unwrap();
        sup.set_config_path(&cfg_path);
        sup.bootstrap().unwrap();
        wait_state(&sup, "alpha", ProgramState::Running);
        wait_state(&sup, "beta", ProgramState::Running);

        let sup2 = Arc::clone(&sup);
        let h = std::thread::Builder::new()
            .name("shutdown-order-supervisor".into())
            .spawn(move || sup2.run())
            .unwrap();
        sup.request_shutdown();
        h.join().unwrap();

        let observed = std::fs::read_to_string(&marker).unwrap_or_default();
        let lines: Vec<&str> = observed.lines().map(str::trim).collect();
        assert_eq!(
            lines,
            ["alpha", "beta"],
            "shutdown stops the highest-priority app first: {observed:?}"
        );
        let st = sup.state.lock().unwrap();
        for name in ["alpha", "beta"] {
            assert_eq!(st.programs[name].state(), ProgramState::Stopped);
            assert!(st.programs[name].pid().is_none(), "{name} reaped");
        }
        drop(st);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D1: a staged app is not recorded in `st.apps` by apply — so an abort
    /// leaves no phantom app record behind, while the program survives the
    /// apply's `keep` filter.
    #[test]
    fn staged_app_not_recorded_by_apply() {
        let (sup, dir, h) = adhoc_harness("no-phantom");
        adhoc_up(
            &sup,
            AdhocSpec {
                name: Some("web".into()),
                ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
            },
        )
        .unwrap();
        // A full apply while staged must not persist the app record.
        sup.cmd_apply(&ApplyScope::All, false).unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(
                !st.apps.iter().any(|a| a.name == "web"),
                "staged app must not enter apps: {:?}",
                st.apps.iter().map(|a| &a.name).collect::<Vec<_>>()
            );
            assert!(
                st.programs.contains_key("web"),
                "program survives the apply"
            );
        }
        // Abort: no app record, no program, no file.
        sup.cmd_adhoc_abort("web").unwrap();
        let st = sup.state.lock().unwrap();
        assert!(!st.apps.iter().any(|a| a.name == "web"));
        assert!(!st.programs.contains_key("web"));
        drop(st);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- compose up (add-compose-up section 3) --------------------------------

    /// A two-program declaration whose programs start instantly (startsecs 0)
    /// and are pulled up by the daemon start rules.
    fn compose_decl(extra: &str) -> String {
        let sleep = sleep_bin().to_str().unwrap().replace('\\', "/");
        format!(
            "[app]\ndesc = 'compose up test'\n\n\
             [program.web]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\n\
             restart = 'always'\n{extra}\n\
             [program.worker]\ncommand = '{sleep}'\nargs = ['31']\nstartsecs = 0.0\n\
             restart = 'always'\ndepends_on = ['web']\n"
        )
    }

    /// The declaration base dir: created once per test and REUSED for every
    /// submission — it is pinned into the snapshot as the work_dir, so a
    /// changing base dir would flip the classification to needs-update.
    fn compose_base(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("ak-compose-base-{tag}-{}", unique_tag()));
        // The base dir becomes the programs' work_dir: it must exist for the
        // spawn to succeed.
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn compose_req(base: &Path, name: &str, content: &str, force: bool) -> ComposeUpRequest {
        ComposeUpRequest {
            name: name.to_string(),
            content: content.to_string(),
            base_dir: base.to_path_buf(),
            caller_path: None,
            force,
            vars: BTreeMap::new(),
        }
    }

    fn compose_up(
        sup: &Supervisor,
        req: &ComposeUpRequest,
    ) -> std::result::Result<ComposeUpStaged, ComposeUpError> {
        sup.cmd_compose_up(req)
    }

    /// Poll the shared wait tracker until every wait settles (the same loop
    /// the endpoint runs on its connection thread).
    fn wait_compose(sup: &Supervisor, staged: &ComposeUpStaged) {
        let mut tracker = ComposeWaitTracker::new(&staged.waits);
        let deadline = Instant::now() + Duration::from_secs(15);
        while !tracker.finished() {
            for (program, outcome) in tracker.poll(sup) {
                assert!(
                    matches!(outcome, StartupOutcome::Started { .. }),
                    "program {program} failed its judgement: {outcome:?}"
                );
            }
            assert!(Instant::now() < deadline, "compose waits did not settle");
            std::thread::sleep(STARTUP_POLL);
        }
    }

    /// 3.2 success: a fresh declaration spawns every program in dependency
    /// order, all judgements pass and the commit lands ONE top-level record;
    /// the staged entry is gone afterwards.
    #[test]
    fn compose_up_fresh_spawns_all_then_lands_record() {
        let (sup, dir, h) = adhoc_harness("compose-fresh");
        let base = compose_base("fresh");
        let req = compose_req(&base, "shop", &compose_decl(""), false);
        let staged = compose_up(&sup, &req).unwrap();
        assert!(!staged.identical && !staged.unchanged);
        assert_eq!(staged.waits.len(), 2, "both programs pulled: {staged:?}");
        assert!(staged.skipped.is_empty(), "{staged:?}");
        // Spawn order is dependency-first (declaration_order).
        assert_eq!(staged.waits[0].program, "web");
        assert_eq!(staged.waits[1].program, "worker");
        // Nothing is on disk yet — only the invisible placeholder.
        assert!(!dir.join("app.d").join("shop.toml").exists());
        assert!(
            dir.join("app.d").join("shop.toml.pending").exists(),
            "placeholder staged at the top level"
        );

        wait_compose(&sup, &staged);
        let out = adhoc_commit(&sup, "shop").unwrap();
        assert!(!out.partial);
        let record = dir.join("app.d").join("shop.toml");
        assert!(record.exists(), "the record landed at the top level");
        assert!(!dir.join("app.d").join("shop.toml.pending").exists());
        let text = std::fs::read_to_string(&record).unwrap();
        assert!(
            text.contains("[program.web]") && text.contains("[program.worker]"),
            "{text}"
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(st.apps.iter().any(|a| a.name == "shop"));
            assert!(!st.staged.contains_key("shop"), "staged cleared by commit");
            assert_eq!(st.programs["web"].state(), ProgramState::Running);
            assert_eq!(st.programs["worker"].state(), ProgramState::Running);
        }
        // The landed snapshot is exactly what a re-render produces.
        let rendered =
            config::render_declaration(&req.content, &req.base_dir, &req.name, None).unwrap();
        assert_eq!(std::fs::read_to_string(&record).unwrap(), rendered);
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.2 failure recovery: one program failing its startup judgement aborts
    /// the round server-side — the spawned programs are stopped, the
    /// placeholder is discarded and no record residue remains.
    #[test]
    fn compose_up_failed_judgement_rolls_back() {
        let (sup, dir, h) = adhoc_harness("compose-fail");
        let base = compose_base("fail");
        #[cfg(unix)]
        let bad = "\n[program.bad]\ncommand = '/bin/sh'\nargs = ['-c', 'exit 3']\nstartsecs = 0.05\nrestart = 'always'\n";
        #[cfg(windows)]
        let bad = "\n[program.bad]\ncommand = 'cmd'\nargs = ['/c', 'exit 3']\nstartsecs = 0.05\nrestart = 'always'\n";
        let req = compose_req(&base, "shop", &compose_decl(bad), false);
        let staged = compose_up(&sup, &req).unwrap();
        assert_eq!(staged.waits.len(), 3, "{staged:?}");

        let mut tracker = ComposeWaitTracker::new(&staged.waits);
        let mut failed: Option<(String, StartupOutcome)> = None;
        let deadline = Instant::now() + Duration::from_secs(15);
        while !tracker.finished() && failed.is_none() {
            for (program, outcome) in tracker.poll(&sup) {
                if !matches!(outcome, StartupOutcome::Started { .. }) {
                    failed = Some((program, outcome));
                }
            }
            assert!(Instant::now() < deadline, "waits did not settle");
            std::thread::sleep(STARTUP_POLL);
        }
        let (program, outcome) = failed.expect("the failing program must be reported");
        assert_eq!(program, "bad");
        assert!(
            matches!(
                outcome,
                StartupOutcome::Failed {
                    phase: "startup",
                    ..
                }
            ),
            "{outcome:?}"
        );

        // The endpoint aborts through the shared staged machinery.
        sup.cmd_adhoc_abort("shop").unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.staged.contains_key("shop"));
            assert!(
                !st.programs.contains_key("web")
                    && !st.programs.contains_key("worker")
                    && !st.programs.contains_key("bad"),
                "every program of the round is dropped"
            );
        }
        assert!(!dir.join("app.d").join("shop.toml").exists(), "no record");
        assert!(
            !dir.join("app.d").join("shop.toml.pending").exists(),
            "no placeholder residue"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.2 skip rules: `restart=no` programs and `unless-stopped` programs
    /// with a user stop record are created but not pulled up, with the notice
    /// attached; the rest of the declaration proceeds.
    #[test]
    fn compose_up_skips_no_policy_and_user_stopped() {
        let (sup, dir, h) = adhoc_harness("compose-skip");
        let base = compose_base("skip");
        let sleep = sleep_bin().to_str().unwrap().replace('\\', "/");
        let decl = format!(
            "[program.no]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\nrestart = 'no'\n\n\
             [program.held]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\n\
             restart = 'unless-stopped'\n\n\
             [program.up]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\nrestart = 'always'\n"
        );
        // A pre-existing user stop record for `held` (persisted-set level).
        sup.state.lock().unwrap().user_stopped.insert("held".into());

        let req = compose_req(&base, "shop", &decl, false);
        let staged = compose_up(&sup, &req).unwrap();
        assert_eq!(staged.waits.len(), 1, "only `up` is pulled: {staged:?}");
        assert_eq!(staged.waits[0].program, "up");
        let skips: std::collections::BTreeMap<_, _> = staged
            .skipped
            .iter()
            .map(|s| (s.program.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(skips.len(), 2, "{staged:?}");
        assert!(skips["no"].contains("restart=no"), "{skips:?}");
        assert!(skips["held"].contains("user stop record"), "{skips:?}");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["no"].state(), ProgramState::Stopped);
            assert_eq!(st.programs["held"].state(), ProgramState::Stopped);
        }
        // The user stop record was NOT consumed by the round.
        assert!(sup.state.lock().unwrap().user_stopped.contains("held"));
        wait_compose(&sup, &staged);
        adhoc_commit(&sup, "shop").unwrap();
        assert!(dir.join("app.d").join("shop.toml").exists());
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3, branch 1: a byte-identical resubmission with everything running is
    /// the `unchanged` no-operation — no write, no spawn, no staged entry.
    #[test]
    fn compose_identical_all_running_is_unchanged() {
        let (sup, dir, h) = adhoc_harness("compose-idem");
        let base = compose_base("idem");
        let content = compose_decl("");
        let first = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        wait_compose(&sup, &first);
        adhoc_commit(&sup, "shop").unwrap();
        let record = dir.join("app.d").join("shop.toml");
        let before = std::fs::read_to_string(&record).unwrap();
        let mtime = std::fs::metadata(&record).unwrap().modified().unwrap();
        let pids: Vec<(Option<u32>, Option<u32>)> = {
            let st = sup.state.lock().unwrap();
            vec![(st.programs["web"].pid(), st.programs["worker"].pid())]
        };

        let again = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        assert!(again.identical, "{again:?}");
        assert!(again.unchanged, "everything is running: {again:?}");
        assert!(
            again.waits.is_empty() && again.skipped.is_empty(),
            "{again:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "no write"
        );
        assert_eq!(
            std::fs::metadata(&record).unwrap().modified().unwrap(),
            mtime,
            "mtime untouched"
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].pid(), pids[0].0, "no restart");
            assert_eq!(st.programs["worker"].pid(), pids[0].1);
            assert!(!st.staged.contains_key("shop"), "identical stages nothing");
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3, branch 2: identical content with a program stopped but free of a
    /// user stop record pulls it up — ensure-running — without rewriting the
    /// record. (The stopped-without-record state is reached the same way the
    /// daemon produces it: the program was skipped at spawn time and its stop
    /// record was later cleared by an explicit start elsewhere.)
    #[test]
    fn compose_identical_pulls_up_stopped_programs() {
        let (sup, dir, h) = adhoc_harness("compose-ensure");
        let base = compose_base("ensure");
        let sleep = sleep_bin().to_str().unwrap().replace('\\', "/");
        // The worker is `unless-stopped` and seeded with a stop record, so the
        // fresh round creates it WITHOUT spawning (no in-memory user-stopped
        // flag — unlike ManagedProgram::stop()).
        let content = format!(
            "[program.web]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\nrestart = 'always'\n\n\
             [program.worker]\ncommand = '{sleep}'\nargs = ['31']\nstartsecs = 0.0\n\
             restart = 'unless-stopped'\n"
        );
        sup.state
            .lock()
            .unwrap()
            .user_stopped
            .insert("worker".into());
        let first = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        assert!(
            first.waits.iter().all(|w| w.program != "worker"),
            "{first:?}"
        );
        wait_compose(&sup, &first);
        adhoc_commit(&sup, "shop").unwrap();
        // The record is gone: the program is now a plain stopped program the
        // daemon start rules would pull up.
        sup.state.lock().unwrap().user_stopped.remove("worker");
        assert_eq!(
            sup.state.lock().unwrap().programs["worker"].state(),
            ProgramState::Stopped
        );
        let record = dir.join("app.d").join("shop.toml");
        let before = std::fs::read_to_string(&record).unwrap();

        let again = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        assert!(again.identical && !again.unchanged, "{again:?}");
        assert_eq!(again.waits.len(), 1);
        assert_eq!(again.waits[0].program, "worker");
        wait_compose(&sup, &again);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["worker"].state(), ProgramState::Running);
        }
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "the record is not rewritten by ensure-running"
        );
        // Committing without a staged entry is an error — the endpoint simply
        // never commits this branch.
        assert!(adhoc_commit(&sup, "shop").is_err());
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3, branch 2 in its end-to-end reachable shape: a program that dropped
    /// to `exited` on its own (`on-failure` with an expected exit code) is in
    /// exactly the "not running, no user stop record" shape a daemon boot
    /// loads, so the identical submission pulls it up without rewriting the
    /// record — the same gate set the `stopped` branch applies.
    #[test]
    fn compose_identical_pulls_up_exited_programs() {
        let (sup, dir, h) = adhoc_harness("compose-exited");
        let base = compose_base("exited");
        let sleep = sleep_bin().to_str().unwrap().replace('\\', "/");
        // `brief` outlives the startsecs-0 judgement (~first poll) and then
        // exits 0 — inside `on-failure`'s expected list, so it lands `exited`
        // and stays there (process-management spec: on-failure 对期望退出码不重启).
        #[cfg(unix)]
        let brief = "\n[program.brief]\ncommand = '/bin/sh'\nargs = ['-c', 'sleep 1']\n\
                     startsecs = 0.0\nrestart = 'on-failure'\n";
        #[cfg(windows)]
        let brief = "\n[program.brief]\ncommand = 'cmd'\n\
                     args = ['/c', 'ping -n 2 127.0.0.1 >nul']\n\
                     startsecs = 0.0\nrestart = 'on-failure'\n";
        let content = format!(
            "[program.web]\ncommand = '{sleep}'\nargs = ['30']\nstartsecs = 0.0\n\
             restart = 'always'\n{brief}"
        );
        let first = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        wait_compose(&sup, &first);
        adhoc_commit(&sup, "shop").unwrap();
        wait_state(&sup, "brief", ProgramState::Exited);
        assert!(
            !sup.state.lock().unwrap().user_stopped.contains("brief"),
            "a natural exit writes no user stop record"
        );
        let record = dir.join("app.d").join("shop.toml");
        let before = std::fs::read_to_string(&record).unwrap();
        let web_pid = sup.state.lock().unwrap().programs["web"].pid();

        let again = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        assert!(again.identical && !again.unchanged, "{again:?}");
        assert_eq!(again.waits.len(), 1, "only the exited program: {again:?}");
        assert_eq!(again.waits[0].program, "brief", "{again:?}");
        wait_compose(&sup, &again);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["brief"].state(), ProgramState::Running);
            assert_eq!(st.programs["web"].pid(), web_pid, "web untouched");
        }
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "the record is not rewritten by ensure-running"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.3, branch 3: a user stop record keeps the program stopped (with the
    /// notice) and the record itself is never cleared by `up`.
    #[test]
    fn compose_identical_respects_user_stop_records() {
        let (sup, dir, h) = adhoc_harness("compose-hold");
        let base = compose_base("hold");
        let content = compose_decl("");
        let first = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        wait_compose(&sup, &first);
        adhoc_commit(&sup, "shop").unwrap();
        // An explicit stop writes the persisted user stop record.
        sup.cmd_stop("worker").unwrap();
        assert!(sup.state.lock().unwrap().user_stopped.contains("worker"));

        let again = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        assert!(
            again.identical && again.unchanged,
            "nothing pulled: {again:?}"
        );
        assert!(again.waits.is_empty(), "{again:?}");
        assert_eq!(again.skipped.len(), 1, "{again:?}");
        assert_eq!(again.skipped[0].program, "worker");
        assert!(
            again.skipped[0].reason.contains("user stop record"),
            "{again:?}"
        );
        assert_eq!(
            sup.state.lock().unwrap().programs["worker"].state(),
            ProgramState::Stopped
        );
        // The record survives `up`.
        assert!(sup.state.lock().unwrap().user_stopped.contains("worker"));
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4: a differing top-level record without `force` is a conflict that
    /// carries the preview and changes nothing; with `force` the old programs
    /// are stopped, the record is rewritten and the new definition is spawned.
    #[test]
    fn compose_needs_update_gate_and_force_update() {
        let (sup, dir, h) = adhoc_harness("compose-update");
        let base = compose_base("upd");
        let content = compose_decl("");
        let first = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap();
        wait_compose(&sup, &first);
        adhoc_commit(&sup, "shop").unwrap();
        let record = dir.join("app.d").join("shop.toml");
        let before = std::fs::read_to_string(&record).unwrap();
        let pid = sup.state.lock().unwrap().programs["web"].pid();

        // A changed declaration without force: conflict, zero side effects.
        let changed = compose_decl("").replace("args = ['30']", "args = ['45']");
        let err = compose_up(&sup, &compose_req(&base, "shop", &changed, false)).unwrap_err();
        let ComposeUpError::Conflict(pv) = &err else {
            panic!("expected a conflict, got {err:?}");
        };
        assert_eq!(pv.class, ComposeClass::NeedsUpdate);
        assert!(!pv.diff.is_empty(), "the preview carries a diff: {pv:?}");
        assert!(pv.programs.iter().any(|p| p.program == "web"), "{pv:?}");
        assert_eq!(err.http_status(), 409);
        assert_eq!(std::fs::read_to_string(&record).unwrap(), before);
        assert_eq!(sup.state.lock().unwrap().programs["web"].pid(), pid);

        // With force: stop old → land new → spawn new.
        let staged = compose_up(&sup, &compose_req(&base, "shop", &changed, true)).unwrap();
        assert!(!staged.identical);
        wait_compose(&sup, &staged);
        adhoc_commit(&sup, "shop").unwrap();
        let after = std::fs::read_to_string(&record).unwrap();
        assert_ne!(after, before);
        assert!(after.contains("\"45\""), "{after}");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].state(), ProgramState::Running);
            assert_ne!(
                st.programs["web"].pid(),
                pid,
                "the old process was replaced"
            );
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4 takeover: a same-name run product in `adhoc/` is classified, and a
    /// forced submission stops the run program, DELETES the adhoc record and
    /// lands the compose record at the top level.
    #[test]
    fn compose_takeover_absorbs_adhoc_record() {
        let (sup, dir, h) = adhoc_harness("compose-takeover");
        let base = compose_base("take");
        // The run product: an ad-hoc app registered (and running) as `shop`.
        let spec = AdhocSpec {
            name: Some("shop".into()),
            restart: Some(crate::config::RestartPolicy::Always),
            ..spec_for(sleep_bin().to_str().unwrap(), &["30"])
        };
        adhoc_up(&sup, spec).unwrap();
        adhoc_commit(&sup, "shop").unwrap();
        let adhoc_record = dir.join("app.d").join("adhoc").join("shop.toml");
        assert!(adhoc_record.exists());
        let old_pid = sup.state.lock().unwrap().programs["shop"].pid();
        assert!(old_pid.is_some());

        let content = compose_decl("");
        // Classification first (no force): conflict with the takeover preview.
        let err = compose_up(&sup, &compose_req(&base, "shop", &content, false)).unwrap_err();
        let ComposeUpError::Conflict(pv) = &err else {
            panic!("expected a conflict, got {err:?}");
        };
        assert_eq!(pv.class, ComposeClass::AdhocTakeover);
        assert_eq!(pv.record_path, adhoc_record);
        assert!(adhoc_record.exists(), "no force → nothing touched");

        // Forced: takeover.
        let staged = compose_up(&sup, &compose_req(&base, "shop", &content, true)).unwrap();
        assert!(!staged.identical);
        assert!(!adhoc_record.exists(), "the adhoc record was deleted");
        wait_compose(&sup, &staged);
        adhoc_commit(&sup, "shop").unwrap();
        let top = dir.join("app.d").join("shop.toml");
        assert!(top.exists(), "the compose record landed at the top level");
        assert!(
            !dir.join("app.d").join("adhoc").join("shop.toml").exists(),
            "still no adhoc record"
        );
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["web"].state(), ProgramState::Running);
            assert_ne!(
                st.programs["web"].pid(),
                old_pid,
                "the run program was stopped and replaced"
            );
            assert!(!st.programs.contains_key("shop"), "the old program is gone");
        }
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.4: an external deployment link is refused with or without `force`
    /// (the preview carries the `ak remove` guidance).
    #[test]
    fn compose_external_record_refused_even_with_force() {
        let (sup, dir, h) = adhoc_harness("compose-external");
        let base = compose_base("ext");
        let outside = dir.join("outside.toml");
        std::fs::write(&outside, "[program.web]\ncommand = 'sleep 5'\n").unwrap();
        std::fs::create_dir_all(dir.join("app.d")).unwrap();
        link_for_test(&outside, &dir.join("app.d").join("shop.toml"));

        let content = compose_decl("");
        for force in [false, true] {
            let err = compose_up(&sup, &compose_req(&base, "shop", &content, force)).unwrap_err();
            let ComposeUpError::Conflict(pv) = &err else {
                panic!("expected a conflict, got {err:?}");
            };
            assert_eq!(pv.class, ComposeClass::ExternalRefused);
            assert!(pv.hint.contains("ak remove"), "{pv:?}");
            assert_eq!(err.http_status(), 409);
            assert!(
                std::fs::read_to_string(&outside)
                    .unwrap()
                    .contains("[program.web]"),
                "the external config is untouched"
            );
        }
        assert!(
            sup.state.lock().unwrap().programs.is_empty(),
            "nothing was ever spawned"
        );
        stop_adhoc(&sup, h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The compose dependency order is deps-first with a name tie-break,
    /// regardless of declaration order.
    #[test]
    fn declaration_order_puts_dependencies_first() {
        let app = config::resolve_app(
            "shop",
            Path::new("x.toml"),
            &toml::from_str::<crate::config::AppRaw>(
                "[program.c]\ncommand = 'true'\ndepends_on = ['b']\n\n\
                 [program.b]\ncommand = 'true'\ndepends_on = ['a']\n\n\
                 [program.a]\ncommand = 'true'\n\n\
                 [program.solo]\ncommand = 'true'\n",
            )
            .unwrap(),
            None,
        )
        .unwrap();
        // Level-batched Kahn: level 1 is {a, solo} (no in-declaration deps,
        // name order), then b, then c — every dependency precedes its
        // dependents.
        assert_eq!(
            declaration_order(&app.programs),
            vec!["a", "solo", "b", "c"]
        );
    }

    // -- add-dev-webui engine (host profiles) -------------------------------

    /// A dev config pinned into the temp root so "nothing was created" is
    /// observable (the built-in defaults point outside the test tree).
    fn dev_config_in(dir: &Path) -> DaemonConfig {
        let mut config = DaemonConfig::default();
        config.daemon.log_dir = dir.join("logs");
        config.daemon.state_dir = Some(dir.join("state"));
        config
    }

    /// Build a `Host::Dev` supervisor from an in-memory declaration and
    /// bootstrap it. Returns `(supervisor, temp root, declaration path)`.
    fn dev_sup(tag: &str, text: &str) -> (Arc<Supervisor>, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ak-test-dev-{}-{tag}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let decl = dir.join(config::DECLARATION_FILE);
        std::fs::write(&decl, text).unwrap();
        let config = dev_config_in(&dir);
        let sup = Supervisor::new_for(Host::Dev, config, &dir).unwrap();
        let vars = config::declaration_builtin_vars(&dir);
        let caller_path = std::env::var_os("PATH");
        let parsed = config::resolve_declaration_for_run(
            text,
            &dir,
            "demo",
            caller_path.as_deref(),
            &vars,
            None,
        )
        .unwrap();
        let mut app = parsed.app;
        // `resolve_declaration_for_run` uses a synthetic path; the dev entry
        // point passes the real declaration file as the app path.
        app.path = decl.clone();
        sup.bootstrap_resolved(app).unwrap();
        (sup, dir, decl)
    }

    fn finish_dev(sup: &Supervisor, dir: &Path) {
        sup.stop_start_order_reverse();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 1.1: the policy table is a pure function of the host; every axis has
    /// its documented value on both sides.
    #[test]
    fn host_policy_axis_table() {
        let daemon = Host::Daemon.policy();
        assert_eq!(daemon.pull_up, PullUp::HonorRestartPolicy);
        assert_eq!(daemon.deps_ready, DepsReady::Running);
        assert_eq!(daemon.persistence, Persistence::Disk);
        assert_eq!(daemon.registry, RegistryWatch::Scan);
        assert_eq!(daemon.lifetime, Lifetime::Perpetual);
        assert_eq!(daemon.stop_order, StopOrder::PriorityReverse);
        assert_eq!(daemon.poll_interval, PollInterval::Configured);
        assert!(daemon.default_log_file);

        let dev = Host::Dev.policy();
        assert_eq!(dev.pull_up, PullUp::Always);
        assert_eq!(dev.deps_ready, DepsReady::RunningAndHealthy);
        assert_eq!(dev.persistence, Persistence::Memory);
        assert_eq!(dev.registry, RegistryWatch::None);
        assert_eq!(dev.lifetime, Lifetime::UntilAllTerminal);
        assert_eq!(dev.stop_order, StopOrder::StartOrderReverse);
        assert_eq!(dev.poll_interval, PollInterval::Fixed(DEV_POLL_INTERVAL));
        assert!(!dev.default_log_file);

        assert_eq!(Host::Daemon.console_mode(), "daemon");
        assert_eq!(Host::Dev.console_mode(), "dev");
    }

    /// 2.1: a memory-only host creates neither `log_dir` nor `state_dir`,
    /// before or after stop/start, and `new` still means `Host::Daemon`.
    #[cfg(unix)]
    #[test]
    fn dev_constructor_creates_no_dirs_and_keeps_flags_in_memory() {
        let dir = std::env::temp_dir().join(format!("ak-test-dev-zero-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dev_config_in(&dir);
        let sup = Supervisor::new_for(Host::Dev, config, &dir).unwrap();
        assert!(!dir.join("logs").exists(), "log_dir must not be created");
        assert!(!dir.join("state").exists(), "state_dir must not be created");
        assert!(
            sup.state.lock().unwrap().state_dir.as_os_str().is_empty(),
            "memory host keeps an empty state_dir"
        );

        let text = "[program.p]\ncommand='sleep 30'\nrestart='no'\nstartsecs=0.0\n";
        let vars = config::declaration_builtin_vars(&dir);
        let parsed = config::resolve_declaration_for_run(
            text,
            &dir,
            "demo",
            std::env::var_os("PATH").as_deref(),
            &vars,
            None,
        )
        .unwrap();
        sup.bootstrap_resolved(parsed.app).unwrap();
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["p"]);

        sup.cmd_stop("p").unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(st.user_stopped.contains("p"), "in-memory stop flag");
            assert!(!dir.join("state").join("state.json").exists());
        }
        assert!(!dir.join("logs").exists() && !dir.join("state").exists());

        sup.cmd_start("p").unwrap();
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.user_stopped.contains("p"), "in-memory flag cleared");
        }
        assert!(!dir.join("logs").exists() && !dir.join("state").exists());

        sup.stop_start_order_reverse();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `Supervisor::new` is exactly the daemon host (signature/behavior
    /// unchanged for existing callers).
    #[test]
    fn new_is_the_daemon_host() {
        let (sup, _file) = setup("demo", "[program.p]\ncommand='true'\n");
        assert_eq!(sup.host(), Host::Daemon);
    }

    /// 2.2: `bootstrap_resolved` inserts the app record (declaration path),
    /// picks the spawn shape per host, starts in priority/dependency order,
    /// and touches neither `app_dir` nor pending/file stamps.
    #[cfg(unix)]
    #[test]
    fn bootstrap_resolved_orders_and_never_scans_app_dir() {
        let text = "[app]\nname='demo'\npriority = 0\n\n\
                    [program.c]\ncommand='sleep 30'\ndepends_on=['b']\nstartsecs=0.0\n\n\
                    [program.b]\ncommand='sleep 30'\ndepends_on=['a']\nstartsecs=0.0\n\n\
                    [program.a]\ncommand='sleep 30'\nstartsecs=0.0\n";
        let (sup, dir, decl) = dev_sup("boot", text);
        // `a` has no dependencies, so it is the only one that can start on
        // the first pass; `b`/`c` wait.
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["a"]);
        assert_eq!(
            sup.state.lock().unwrap().programs["b"].state(),
            ProgramState::Stopped
        );

        // Tick `a` to running like the supervision loop would, then the next
        // `start_eligible` releases `b`, and so on.
        wait_state(&sup, "a", ProgramState::Running);
        sup.start_eligible();
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["a", "b"]);
        wait_state(&sup, "b", ProgramState::Running);
        sup.start_eligible();
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["a", "b", "c"]);

        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.apps.len(), 1, "one in-memory app record");
            assert_eq!(st.apps[0].name, "demo");
            assert_eq!(st.apps[0].path, decl, "record path is the declaration");
            assert!(st.pending.is_empty(), "dev produces no pending");
            assert!(st.file_stamps.is_empty(), "no disk scan stamps");
            assert!(
                st.programs["a"].spawn_mode() == crate::program::SpawnMode::DevPrefixed,
                "multi-program dev run forwards prefixed lines"
            );
        }
        // The daemon-style app_dir was never created or read.
        assert!(!dir.join("app.d").exists());
        finish_dev(&sup, &dir);
    }

    /// 2.2 / 4.2: `bootstrap_resolved` converges the shapes: a single
    /// program is always `DevSingle` (pty vs pipe is chosen at spawn from
    /// `ak dev`'s stdio), a multi-program run is always `DevPrefixed`.
    #[cfg(unix)]
    #[test]
    fn bootstrap_resolved_spawn_shape_is_single_or_prefixed() {
        let single = "[program.solo]\ncommand='sleep 30'\nstartsecs=0.0\n";
        let (sup, dir, _decl) = dev_sup("single-shape", single);
        assert_eq!(
            sup.state.lock().unwrap().programs["solo"].spawn_mode(),
            crate::program::SpawnMode::DevSingle,
            "single program uses the converged DevSingle shape"
        );
        finish_dev(&sup, &dir);

        let multi = "[program.web]\ncommand='sleep 30'\nstartsecs=0.0\n\n                     [program.api]\ncommand='sleep 30'\nstartsecs=0.0\n";
        let (sup, dir, _decl) = dev_sup("multi-shape", multi);
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["web"].spawn_mode(),
                crate::program::SpawnMode::DevPrefixed
            );
            assert_eq!(
                st.programs["api"].spawn_mode(),
                crate::program::SpawnMode::DevPrefixed
            );
        }
        finish_dev(&sup, &dir);
    }

    /// 3.1: the dev host's rings use the declared `log.buffer_size` (default
    /// 2MB), never the daemon `log_buffer_size`; its log_dir points at the
    /// declaration directory's `.appkeeper/logs/` but stays uncreated while
    /// the effective `log.file` is false.
    #[cfg(unix)]
    #[test]
    fn dev_log_buffer_bytes_follow_declaration_and_builtin_default() {
        let dir = std::env::temp_dir().join(format!("ak-test-dev-cap-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = dev_config_in(&dir);
        // A dev run must not read the daemon global key: even a value pinned
        // on the in-process config is ignored in favor of the built-in 2MB.
        config.daemon.log_buffer_size = "1MB".into();
        let sup = Supervisor::new_for(Host::Dev, config, &dir).unwrap();
        let text = "[program.p]\ncommand='sleep 30'\nrestart='no'\nstartsecs=0.0\n\
                    log = { buffer_size = \"30\" }\n\n\
                    [program.q]\ncommand='sleep 30'\nrestart='no'\nstartsecs=0.0\n";
        let parsed = config::resolve_declaration_for_run(
            text,
            &dir,
            "demo",
            std::env::var_os("PATH").as_deref(),
            &config::declaration_builtin_vars(&dir),
            None,
        )
        .unwrap();
        sup.bootstrap_resolved(parsed.app).unwrap();
        let (ring, p_budget, q_budget, p_log_dir) = {
            let st = sup.state.lock().unwrap();
            let p = &st.programs["p"];
            let q = &st.programs["q"];
            (
                p.ring(pump::Stream::Out),
                p.log_buffer_bytes(),
                q.log_buffer_bytes(),
                p.log_dir.clone(),
            )
        };
        assert_eq!(
            p_log_dir,
            dir.join(".appkeeper").join("logs"),
            "dev log_dir is beside the declaration"
        );
        assert!(
            !dir.join(".appkeeper").exists(),
            "dev log_dir is not created while log.file is false"
        );
        assert!(
            !dir.join("logs").exists(),
            "daemon log_dir must not be created"
        );
        {
            let st = sup.state.lock().unwrap();
            assert!(!st.programs["p"].log_file_enabled());
            assert!(!st.programs["q"].log_file_enabled());
        }
        assert_eq!(p_budget, 30, "declared log.buffer_size overrides");
        assert_eq!(
            q_budget,
            config::DEFAULT_LOG_BUFFER_BYTES,
            "undeclared program gets the built-in 2MB, not daemon 1MB"
        );
        let doc = crate::server::status_doc(&sup);
        assert_eq!(
            doc.daemon.log_buffer_bytes,
            config::DEFAULT_LOG_BUFFER_BYTES,
            "dev daemon projection is the built-in 2MB"
        );
        let p_info = doc.programs.iter().find(|p| p.name == "p").unwrap();
        let q_info = doc.programs.iter().find(|p| p.name == "q").unwrap();
        assert_eq!(p_info.log_buffer_bytes, 30, "program override projected");
        assert_eq!(q_info.log_buffer_bytes, config::DEFAULT_LOG_BUFFER_BYTES);

        // 30 bytes of the 6-7 byte lines: line-8..line-11 fit (26 bytes),
        // adding line-7 would exceed the budget.
        for i in 0..12 {
            ring.push(format!("line-{i}"));
        }
        assert_eq!(
            ring.tail(100),
            vec!["line-8", "line-9", "line-10", "line-11"],
            "only the newest lines fitting the byte budget remain"
        );
        sup.stop_start_order_reverse();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.1/2.1: the dev host applies `default_log_file = false`; a declared
    /// `log.file = true` turns the disk sink on and creates the declaration
    /// directory's `.appkeeper/logs/` (never the daemon `log_dir`).
    #[cfg(unix)]
    #[test]
    fn dev_log_file_defaults_false_and_true_writes_beside_the_declaration() {
        let (sup, dir, _decl) = dev_sup(
            "log-file-on",
            "[program.p]\ncommand='sh'\nargs=['-c', 'echo hello-log']\n\
             startsecs=0.0\nrestart='no'\nlog = { file = true }\n",
        );
        assert!(sup.state.lock().unwrap().programs["p"].log_file_enabled());
        let deadline = Instant::now() + Duration::from_secs(5);
        let log = dir.join(".appkeeper").join("logs").join("p.out.log");
        while Instant::now() < deadline {
            if std::fs::read_to_string(&log).is_ok_and(|s| s.contains("hello-log")) {
                break;
            }
            if let Some(p) = sup.state.lock().unwrap().programs.get_mut("p") {
                p.tick(Instant::now());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = std::fs::read_to_string(&log)
            .unwrap_or_else(|e| panic!("{} not written: {e}", log.display()));
        assert!(text.contains("hello-log"), "{text:?}");
        assert!(
            !dir.join("logs").exists(),
            "the daemon log_dir is never touched by dev"
        );
        finish_dev(&sup, &dir);
    }

    /// 2.3: the daemon global budget and per-program override fix the ring
    /// size at construction; changing the global (a reload) does not resize
    /// existing programs, while a newly constructed program takes the new
    /// value.
    #[test]
    fn daemon_global_and_program_override_fix_the_budget_at_construction() {
        let dir = std::env::temp_dir().join(format!("ak-test-budget-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = config::DaemonConfig::default();
        config.daemon.log_dir = dir.join("logs");
        config.daemon.state_dir = Some(dir.join("state"));
        config.daemon.socket = dir.join("ak.sock");
        config.daemon.log_buffer_size = "4MB".into();
        let sup = Supervisor::new_for(Host::Daemon, config, &dir).unwrap();

        let boot = |name: &str, body: &str| {
            let raw: config::AppRaw = toml::from_str(body).unwrap();
            let app = config::resolve_app(name, Path::new("x.toml"), &raw, None).unwrap();
            sup.bootstrap_resolved(app).unwrap();
        };
        boot(
            "app1",
            "[program.p]\ncommand='true'\nrestart='no'\nlog = { buffer_size = \"1MB\" }\n",
        );
        boot("app2", "[program.q]\ncommand='true'\nrestart='no'\n");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(st.programs["p"].log_buffer_bytes(), 1024 * 1024);
            assert_eq!(st.programs["q"].log_buffer_bytes(), 4 * 1024 * 1024);
        }
        let doc = crate::server::status_doc(&sup);
        assert_eq!(doc.daemon.log_buffer_bytes, 4 * 1024 * 1024);
        let p = doc.programs.iter().find(|p| p.name == "p").unwrap();
        let q = doc.programs.iter().find(|p| p.name == "q").unwrap();
        assert_eq!(p.log_buffer_bytes, 1024 * 1024);
        assert_eq!(q.log_buffer_bytes, 4 * 1024 * 1024);

        // A reload changes the global for future programs only.
        {
            let mut st = sup.state.lock().unwrap();
            st.config.daemon.log_buffer_size = "8MB".into();
            assert_eq!(st.config.daemon.log_buffer_bytes(), 8 * 1024 * 1024);
        }
        boot("app3", "[program.r]\ncommand='true'\nrestart='no'\n");
        {
            let st = sup.state.lock().unwrap();
            assert_eq!(
                st.programs["p"].log_buffer_bytes(),
                1024 * 1024,
                "an existing ring keeps its construction-time budget"
            );
            assert_eq!(
                st.programs["q"].log_buffer_bytes(),
                4 * 1024 * 1024,
                "a reload does not retrofit existing programs"
            );
            assert_eq!(
                st.programs["r"].log_buffer_bytes(),
                8 * 1024 * 1024,
                "a newly constructed program uses the new global"
            );
        }
        sup.request_shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.2: a dev ring accumulates across program restarts, a fresh dev
    /// instance starts empty, and lifecycle events never appear in it.
    #[cfg(unix)]
    #[test]
    fn dev_ring_accumulates_across_restarts_and_clears_on_exit() {
        let text = "[program.p]\ncommand='sh'\n                    args=['-c', 'echo loop-line; exit 0']\n                    startsecs=0.0\nrestart='always'\nrestart_backoff=0.05\n";
        let (sup, dir, _decl) = dev_sup("accumulate", text);
        let handle = {
            let sup = sup.clone();
            std::thread::spawn(move || sup.run())
        };
        let ring = {
            let st = sup.state.lock().unwrap();
            st.programs["p"].ring(pump::Stream::Out)
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let count = ring
                .tail(100)
                .iter()
                .filter(|l| l.as_str() == "loop-line")
                .count();
            if count >= 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "no line accumulated across the restart: {:?}",
                ring.tail(100)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let tail = ring.tail(100);
        assert!(
            tail.iter().all(|l| l == "loop-line"),
            "lifecycle events must not enter the ring: {tail:?}"
        );
        assert!(
            !tail.iter().any(|l| l.contains("starting")
                || l.contains("exited")
                || l.contains("restarting")),
            "no lifecycle line in the program log: {tail:?}"
        );
        sup.request_shutdown();
        assert_eq!(handle.join().unwrap(), RunOutcome::Shutdown);

        // A new dev instance has its own (empty) rings: previous run cleared.
        let (fresh, dir2, _decl2) =
            dev_sup("fresh", "[program.p]\ncommand='sleep 30'\nstartsecs=0.0\n");
        assert!(
            fresh.state.lock().unwrap().programs["p"]
                .ring(pump::Stream::Out)
                .tail(10)
                .is_empty(),
            "a new dev instance never sees the previous run's logs"
        );
        finish_dev(&fresh, &dir2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.1: dev starts `restart = "no"` programs once, and a dependency with
    /// a health check gates its dependents until health is confirmed.
    #[cfg(unix)]
    #[test]
    fn dev_pull_up_always_and_health_gated_dependencies() {
        let text = "[program.web]\ncommand='sleep 30'\nrestart='no'\nstartsecs=0.0\n\
                    health_check='true'\n\n\
                    [program.worker]\ncommand='sleep 30'\ndepends_on=['web']\nstartsecs=0.0\n";
        let (sup, dir, _decl) = dev_sup("deps", text);
        // `restart = "no"` did not stop the first start.
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["web"]);
        wait_state(&sup, "web", ProgramState::Running);
        // Running but unconfirmed: the dev gate still holds `worker` back.
        sup.start_eligible();
        assert_eq!(
            sup.state.lock().unwrap().programs["worker"].state(),
            ProgramState::Stopped,
            "health-unconfirmed dependency must not release the dependent"
        );
        // First successful probe releases it.
        {
            let mut st = sup.state.lock().unwrap();
            assert!(!st.programs["web"].health_confirmed());
            st.programs
                .get_mut("web")
                .unwrap()
                .record_health(true, Instant::now());
        }
        sup.start_eligible();
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["web", "worker"]);
        finish_dev(&sup, &dir);
    }

    /// 3.1: the daemon keeps its original gates (no deprecated pull-up, only
    /// `running` dependencies) — the existing behavior, exercised through the
    /// same policy branch.
    #[test]
    fn daemon_gates_remain_unchanged() {
        let (sup, _file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand='sleep 30'\nrestart='no'\n",
        );
        sup.start_eligible();
        assert_eq!(
            sup.state.lock().unwrap().programs["p"].state(),
            ProgramState::Stopped,
            "restart=no is never pulled up by the daemon"
        );
        assert!(sup.state.lock().unwrap().start_order.is_empty());
    }

    /// 3.2: a dev run ends naturally when every program is terminal.
    #[cfg(unix)]
    #[test]
    fn dev_run_returns_all_terminal() {
        let (sup, dir, _decl) = dev_sup("natural", "[program.p]\ncommand='true'\nstartsecs=0.0\n");
        let handle = {
            let sup = sup.clone();
            std::thread::spawn(move || sup.run())
        };
        assert_eq!(handle.join().unwrap(), RunOutcome::AllTerminal);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.2: any fatal ends the dev run with `Fatal`.
    #[cfg(unix)]
    #[test]
    fn dev_run_returns_fatal_and_stops_the_rest() {
        let dir = std::env::temp_dir().join(format!("ak-test-dev-fatal-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // An existing file without the execute bit: resolution succeeds,
        // spawn fails, and `startretries = 0` makes it immediately fatal.
        let bad = dir.join("bad");
        std::fs::write(&bad, "").unwrap();
        let mut perms = std::fs::metadata(&bad).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o644);
        }
        std::fs::set_permissions(&bad, perms).unwrap();
        let text = format!(
            "[program.bad]\ncommand={bad:?}\nstartretries=0\nstartsecs=0.0\n\n\
             [program.sleeper]\ncommand='sleep 30'\nstartsecs=0.0\n"
        );
        let decl = dir.join(config::DECLARATION_FILE);
        std::fs::write(&decl, &text).unwrap();
        let config = dev_config_in(&dir);
        let sup = Supervisor::new_for(Host::Dev, config, &dir).unwrap();
        let parsed = config::resolve_declaration_for_run(
            &text,
            &dir,
            "demo",
            std::env::var_os("PATH").as_deref(),
            &config::declaration_builtin_vars(&dir),
            None,
        )
        .unwrap();
        sup.bootstrap_resolved(parsed.app).unwrap();
        let handle = {
            let sup = sup.clone();
            std::thread::spawn(move || sup.run())
        };
        assert_eq!(handle.join().unwrap(), RunOutcome::Fatal);
        let st = sup.state.lock().unwrap();
        assert!(
            !matches!(st.programs["sleeper"].state(), ProgramState::Running),
            "the remaining program is stopped on the fatal exit"
        );
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.2: a signal (modelled as `request_shutdown`) yields `Shutdown`.
    #[cfg(unix)]
    #[test]
    fn dev_run_returns_shutdown_on_request() {
        let (sup, dir, _decl) = dev_sup(
            "shutdown",
            "[program.p]\ncommand='sleep 30'\nstartsecs=0.0\n",
        );
        let handle = {
            let sup = sup.clone();
            std::thread::spawn(move || sup.run())
        };
        wait_state(&sup, "p", ProgramState::Running);
        sup.request_shutdown();
        assert_eq!(handle.join().unwrap(), RunOutcome::Shutdown);
        assert!(matches!(
            sup.state.lock().unwrap().programs["p"].state(),
            ProgramState::Stopped
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.2: `ak dev` stops programs in reverse of their start order. Each
    /// program traps SIGTERM and appends its name, so the marker file
    /// observes the real stop sequence.
    #[cfg(unix)]
    #[test]
    fn dev_stop_order_is_reverse_of_start_order() {
        let dir = std::env::temp_dir().join(format!("ak-test-dev-order-{}", unique_tag()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("marker");
        let mut text = String::new();
        for name in ["first", "second", "third"] {
            text.push_str(&format!(
                "[program.{name}]\ncommand='sh'\n\
                 args=['-c', \"trap 'echo {name} >> {}; exit 0' TERM; sleep 30\"]\n\
                 startsecs=0.2\n\n",
                marker.display()
            ));
        }
        let decl = dir.join(config::DECLARATION_FILE);
        std::fs::write(&decl, &text).unwrap();
        let config = dev_config_in(&dir);
        let sup = Supervisor::new_for(Host::Dev, config, &dir).unwrap();
        let parsed = config::resolve_declaration_for_run(
            &text,
            &dir,
            "demo",
            std::env::var_os("PATH").as_deref(),
            &config::declaration_builtin_vars(&dir),
            None,
        )
        .unwrap();
        sup.bootstrap_resolved(parsed.app).unwrap();
        for name in ["first", "second", "third"] {
            wait_state(&sup, name, ProgramState::Running);
        }
        assert_eq!(
            sup.state.lock().unwrap().start_order,
            vec!["first", "second", "third"]
        );
        sup.stop_start_order_reverse();
        let observed = std::fs::read_to_string(&marker).unwrap_or_default();
        let lines: Vec<&str> = observed.lines().map(str::trim).collect();
        assert_eq!(
            lines,
            ["third", "second", "first"],
            "dev stops in reverse start order: {observed:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 1.2: re-spawning a recorded program does not duplicate its entry.
    #[cfg(unix)]
    #[test]
    fn start_order_is_deduplicated_across_restarts() {
        let (sup, dir, _decl) =
            dev_sup("dedupe", "[program.p]\ncommand='sleep 30'\nstartsecs=0.0\n");
        assert_eq!(sup.state.lock().unwrap().start_order, vec!["p"]);
        sup.cmd_stop("p").unwrap();
        sup.cmd_start("p").unwrap();
        assert_eq!(
            sup.state.lock().unwrap().start_order,
            vec!["p"],
            "a restart keeps one entry at its original position"
        );
        finish_dev(&sup, &dir);
    }

    /// 4.1: the dev action context reports the dev process as host and no
    /// control-plane paths; stopped programs yield an empty `${program.pid}`.
    #[cfg(unix)]
    #[test]
    fn dev_action_context_reports_honestly() {
        let text = "[app]\nname='demo'\n\n\
                    [program.api]\ncommand='sleep 30'\nstartsecs=0.0\n";
        let (sup, dir, decl) = dev_sup("action-ctx", text);
        wait_state(&sup, "api", ProgramState::Running);
        let ctx = sup.action_context();
        assert_eq!(ctx.daemon_pid, std::process::id());
        assert!(ctx.daemon_socket.is_empty());
        assert!(ctx.daemon_log_dir.as_os_str().is_empty());
        assert!(ctx.daemon_app_dir.as_os_str().is_empty());
        assert_eq!(ctx.apps.get("demo"), Some(&decl));
        let pid = ctx.programs["api"].pid.expect("running program has a pid");
        assert_eq!(
            ctx.substitute("${daemon.pid}|${daemon.socket}|${program.api.pid}"),
            format!("{}||{pid}", std::process::id())
        );

        sup.cmd_stop("api").unwrap();
        let ctx = sup.action_context();
        assert!(ctx.programs["api"].pid.is_none());
        assert_eq!(ctx.substitute("${program.api.pid}"), "");
        finish_dev(&sup, &dir);
    }

    /// 4.1: the daemon remains the owner of its configured paths.
    #[test]
    fn daemon_action_context_keeps_configured_paths() {
        let (sup, _app_file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand='sleep 30'\n",
        );
        let ctx = sup.action_context();
        let st = sup.state.lock().unwrap();
        assert_eq!(ctx.daemon_socket, st.config.daemon.socket.to_string_lossy());
        assert_eq!(ctx.daemon_pid, std::process::id());
        assert_eq!(
            ctx.daemon_log_dir,
            config::resolve_path(&st.config.daemon.log_dir, &st.config_dir)
        );
        assert_eq!(
            ctx.daemon_app_dir,
            config::resolve_path(&st.config.daemon.app_dir, &st.config_dir)
        );
        assert_eq!(ctx.apps.get("demo"), Some(&st.apps[0].path));
        drop(st);
    }

    fn json_keys(value: &serde_json::Value) -> std::collections::BTreeSet<String> {
        value.as_object().expect("object").keys().cloned().collect()
    }

    /// 4.2: the dev projection has the same field shape as the daemon's and
    /// reports only true dev values: in-process socket, declaration source,
    /// memory app count, no manager, empty pending/metrics, declaration
    /// config paths.
    #[cfg(unix)]
    #[test]
    fn dev_projection_shape_and_values() {
        let (sup, dir, decl) = dev_sup(
            "projection",
            "[app]\nname='demo'\n\n[program.api]\ncommand='sleep 30'\nstartsecs=0.0\n",
        );
        let doc = crate::server::status_doc(&sup);
        assert_eq!(doc.daemon.socket, "dev (in-process)");
        assert_eq!(doc.daemon.apps, 1, "in-memory app count");
        assert_eq!(doc.daemon.config_source, decl.display().to_string());
        assert_eq!(doc.daemon.managed_by, None);
        assert!(doc.pending.is_empty());
        assert_eq!(doc.programs.len(), 1);
        let program = &doc.programs[0];
        assert_eq!(program.config_path.as_deref(), Some(decl.to_str().unwrap()));
        assert!(program.cpu_percent.is_none());
        assert!(program.mem_bytes.is_none());
        assert_eq!(program.log_rate, crate::metrics::LogRates::default());

        // Shape: identical field sets on both hosts (same serde types).
        let (daemon_sup, _file) = setup(
            "demo",
            "[app]\nautostart = false\n[program.p]\ncommand='sleep 30'\n",
        );
        let daemon_doc = crate::server::status_doc(&daemon_sup);
        let dev_json = serde_json::to_value(&doc).unwrap();
        let daemon_json = serde_json::to_value(&daemon_doc).unwrap();
        assert_eq!(json_keys(&dev_json), json_keys(&daemon_json));
        assert_eq!(
            json_keys(&dev_json["programs"][0]),
            json_keys(&daemon_json["programs"][0])
        );
        finish_dev(&sup, &dir);
    }
}
