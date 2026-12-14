//! Shared "open the web console" plumbing for `ak webui` and the interactive
//! shell's `open` (add-webui-launch-command D8): URL construction with the
//! auto-mode bootstrap token, the `/api/health` readiness probe, the
//! platform browser launcher, and the exit-code/message contract.
//!
//! `ak webui` is split at the side-effect boundary (webui-open-best-effort
//! D1): [`plan`] is pure and decides everything that depends on the console
//! status, the output mode and the session; [`execute`] runs the probe and the
//! launcher and returns only the stderr notes plus the exit code. The URL is
//! printed by the caller *before* [`execute`] runs, so nothing can delay or
//! suppress it, and `execute` never sees it.
//!
//! Nothing here reads the daemon config's `[webui]` section: the console's
//! address and token come from the control plane (`GET /v1/webui`), which is
//! the only way to learn an `auto` token (control-plane spec: daemon-first,
//! MUST NOT read or infer the in-process token).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::client::WebuiStatus;
use crate::config::DEFAULT_WEBUI_LISTEN;

/// Console base URL used when no status is known yet (the daemon was
/// unreachable), matching the built-in `webui.listen` default.
pub(crate) const DEFAULT_WEBUI_URL: &str = "http://127.0.0.1:9877";
/// Total budget for the pre-open readiness probe (control-plane spec: about
/// 5 seconds, covering a console that is still binding right after a reload).
pub(crate) const HEALTH_BUDGET: Duration = Duration::from_secs(5);
/// Delay between readiness probes inside [`HEALTH_BUDGET`].
const HEALTH_POLL: Duration = Duration::from_millis(150);
/// Process exit code for every path where the console is usable (control-plane
/// spec: convenience degradations never fail the command).
const EXIT_OK: i32 = 0;
/// Prefix for the single stderr note a degradation emits. The command exits 0
/// on every one of these paths, so `error:` would be a lie (and would trip CI
/// log matchers and editor problem panes).
const WARNING_PREFIX: &str = "ak: warning: ";
/// Printed when no browser is launched because the session is headless. The
/// URL is on stdout, so this line points there instead of saying "above"
/// (webui-open-best-effort D5: the streams are independent).
const NO_GUI_HINT: &str =
    "no graphical session (DISPLAY/WAYLAND_DISPLAY unset) — open the URL on stdout manually";
/// The one stderr line `ak dev` prints when it skips the browser open because
/// the session is headless. The dev URL is on stderr on the line just above
/// (`ak: dev webui: <url>`), so this says "above" — unlike [`NO_GUI_HINT`],
/// which belongs to `ak webui` and points at stdout.
const DEV_NO_GUI_HINT: &str = "no graphical session (DISPLAY/WAYLAND_DISPLAY unset) — \
     the browser was not opened; open the dev webui URL above manually";

/// How `ak webui` was invoked: the two output-only modes never launch a
/// browser (mutually exclusive at the CLI layer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebuiMode {
    /// Default: probe, then launch the browser.
    Open,
    /// `--print-url`: print the full URL (token included in auto mode).
    PrintUrl,
    /// `--json`: print `{url, listen, auth, opened}`.
    Json,
}

/// Everything one `ak webui` invocation outputs, decided without side effects
/// (webui-open-best-effort D1). `Unavailable` deliberately has no URL field:
/// "no URL when the console is unusable" is then structural, not a convention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Plan {
    /// The daemon reports the console as not enabled / not serving: exit 1
    /// with the operator's repair command, and no URL.
    Unavailable { reason: String },
    /// `--print-url` / `--json`: print this line and exit 0.
    Print { line: String },
    /// Default mode: print `url`, then probe and launch.
    Open { url: String, gui: bool },
}

/// The URL the browser should open. In `auto` mode the bootstrap token rides
/// in `?token=` so the SPA can exchange it for a session cookie and strip it
/// from the address bar (webui-api: 引导 URL); a fixed token MUST NOT be put
/// in a URL.
pub(crate) fn console_url(status: &WebuiStatus) -> String {
    match (status.auth.as_str(), status.token.as_deref()) {
        ("auto", Some(token)) if !token.is_empty() => {
            format!("{}?token={token}", status.url)
        }
        _ => status.url.clone(),
    }
}

/// Why the console cannot be opened at all, with the operator's fix
/// (control-plane spec: not enabled → the enable command; not serving →
/// daemon log / address occupancy). `None` = ready to probe/open.
pub(crate) fn unavailable_reason(status: &WebuiStatus) -> Option<String> {
    if !status.enabled {
        return Some(format!(
            "the web console is not enabled — enable it with \
             `ak config --set webui.listen={}` and then `ak config --reload`",
            status.listen
        ));
    }
    if !status.serving {
        return Some(format!(
            "the web console is enabled but not serving on {} — check the daemon log \
             and whether that address is already in use, then `ak config --reload` to retry",
            status.listen
        ));
    }
    None
}

/// Collapse an error chain onto one line: each degradation is exactly one
/// stderr line (control-plane spec), and `anyhow`'s `{:#}` can still carry
/// newlines from the underlying error.
fn one_line(err: &anyhow::Error) -> String {
    format!("{err:#}").replace('\n', " ").replace('\r', " ")
}

/// Decide everything `ak webui` prints, without any side effect. `gui` is
/// passed in so the decision stays pure and testable (the caller reads
/// [`gui_available`]).
pub(crate) fn plan(status: &WebuiStatus, mode: WebuiMode, gui: bool) -> Plan {
    if let Some(reason) = unavailable_reason(status) {
        return Plan::Unavailable { reason };
    }
    let full = console_url(status);
    match mode {
        WebuiMode::PrintUrl => Plan::Print { line: full },
        WebuiMode::Json => Plan::Print {
            line: serde_json::json!({
                "url": full,
                "listen": status.listen,
                "auth": status.auth,
                // Output modes never launch a browser, so `opened` can only
                // ever be false (webui-open-best-effort D4).
                "opened": false,
            })
            .to_string(),
        },
        WebuiMode::Open => Plan::Open { url: full, gui },
    }
}

/// Run the convenience steps of default mode and report their degradations.
///
/// The caller prints the URL first and flushes; this function only produces
/// the stderr notes and the exit code, so it cannot reorder or suppress the
/// URL (webui-open-best-effort D1). Every degradation exits 0: the console
/// is serving, so the command delivered its artifact.
///
/// - handoff with no locatable session: never probes, never launches, and
///   never falls back to root (handoff-webui-browser D5);
/// - headless: never probes, never launches;
/// - probe failure: the console did not answer `/api/health` in
///   [`HEALTH_BUDGET`], so no browser is launched;
/// - launch failure: the launcher is missing or exited non-zero; no fallback
///   launcher is tried.
pub(crate) fn execute(
    route: &Route,
    probe: impl FnOnce() -> Result<()>,
    launch: impl FnOnce() -> Result<()>,
) -> (i32, Vec<String>) {
    if let Some(caller) = route.handoff_without_session() {
        return (EXIT_OK, vec![no_session_warning(caller)]);
    }
    if !route.gui() {
        // No browser to open: probing would only delay the exit.
        return (EXIT_OK, vec![format!("{WARNING_PREFIX}{NO_GUI_HINT}")]);
    }
    if let Err(e) = probe() {
        let note = format!(
            "{WARNING_PREFIX}the web console is not reachable: {} — check the daemon log \
             and whether the listen address is already in use, then `ak config --reload` \
             to retry",
            one_line(&e)
        );
        return (EXIT_OK, vec![note]);
    }
    if let Err(e) = launch() {
        let note = format!(
            "{WARNING_PREFIX}could not launch the system browser: {} — open the URL on \
             stdout manually",
            one_line(&e)
        );
        return (EXIT_OK, vec![note]);
    }
    (EXIT_OK, Vec::new())
}

/// Whether a graphical session is available for launching a browser. Unix
/// (except macOS) has no built-in desktop session: with neither `DISPLAY`
/// nor `WAYLAND_DISPLAY` set, `xdg-open` cannot work, so no launch is
/// attempted (control-plane spec: 无图形会话). macOS and Windows always have
/// a launcher (`open` / `cmd /C start`) and do not use these variables.
pub(crate) fn gui_session(display: Option<&str>, wayland_display: Option<&str>) -> bool {
    if cfg!(all(unix, not(target_os = "macos"))) {
        let set = |v: Option<&str>| v.is_some_and(|v| !v.trim().is_empty());
        set(display) || set(wayland_display)
    } else {
        true
    }
}

// ---------------------------------------------------------------------------
// privilege handoff (handoff-webui-browser D1-D7)
// ---------------------------------------------------------------------------

/// Session variables copied out of the caller's terminal. The whole
/// environment is never forwarded: it can hold tokens and keys (D3).
const SESSION_KEYS: [&str; 8] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "XAUTHORITY",
    "PATH",
];

/// Follows the caller's `PATH` and must be a regular file (D6).
#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_LAUNCHER: &str = "/usr/bin/xdg-open";
#[cfg(target_os = "macos")]
const DEFAULT_LAUNCHER: &str = "/usr/bin/open";
/// sudo drives the identity switch on the handoff path (D6).
#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_SUDO: &str = "/usr/bin/sudo";

/// The caller's graphical-session variables (`DISPLAY` / `WAYLAND_DISPLAY`
/// among them).
pub(crate) type SessionEnv = BTreeMap<String, String>;

/// One non-root caller to hand the browser launch back to (D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caller {
    pub uid: u32,
    pub gid: Option<u32>,
    pub name: Option<String>,
}

impl Caller {
    fn who(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} (uid {})", self.uid),
            None => format!("uid {}", self.uid),
        }
    }
}

/// Where the browser launch goes: the legacy path, or back to a caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Direct {
        gui: bool,
    },
    Handoff {
        caller: Caller,
        session: Option<SessionEnv>,
    },
}

impl Route {
    /// The value handed to [`plan`]: the handoff path has a graphical session
    /// exactly when the caller's session was located (D4).
    pub(crate) fn gui(&self) -> bool {
        match self {
            Route::Direct { gui } => *gui,
            Route::Handoff { session, .. } => session.is_some(),
        }
    }

    /// The handoff path with no locatable session: URL only, no launch (D5).
    pub(crate) fn handoff_without_session(&self) -> Option<&Caller> {
        match self {
            Route::Handoff {
                caller,
                session: None,
            } => Some(caller),
            _ => None,
        }
    }
}

/// [1.1] Only sudo counts as a caller: euid 0 plus a non-zero `SUDO_UID`.
/// `SUDO_USER` / `SUDO_GID` are hints for the passwd record inside.
pub(crate) fn caller_from(euid: u32, env: &BTreeMap<String, String>) -> Option<Caller> {
    if euid != 0 {
        return None;
    }
    let uid = env.get("SUDO_UID")?.trim().parse::<u32>().ok()?;
    if uid == 0 {
        return None;
    }
    Some(Caller {
        uid,
        gid: env
            .get("SUDO_GID")
            .and_then(|g| g.trim().parse::<u32>().ok()),
        name: env
            .get("SUDO_USER")
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty()),
    })
}

fn has_display(env: &SessionEnv) -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| env.get(*key).is_some_and(|value| !value.trim().is_empty()))
}

/// The whitelisted variables in one `environ` blob (NUL-separated).
pub(crate) fn whitelisted_environ(text: &str) -> SessionEnv {
    text.split('\0')
        .filter_map(|kv| kv.split_once('='))
        .filter(|(key, _)| SESSION_KEYS.contains(key))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// One process in the ancestor chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStep {
    pub pid: u32,
    pub uid: u32,
}

/// [1.2] The first non-root ancestor's whitelisted environment. A broken
/// chain or an unreadable `environ` is `None` (the runtime dir is next).
pub(crate) fn session_from_chain(
    steps: &[ProcStep],
    environ: &BTreeMap<u32, String>,
) -> Option<SessionEnv> {
    let ancestor = steps.iter().find(|step| step.uid != 0)?;
    environ
        .get(&ancestor.pid)
        .map(|text| whitelisted_environ(text))
}

/// [1.3] Session variables derived from `/run/user/<uid>`. `sockets` is
/// `None` when the directory is missing or owned by someone else.
pub(crate) fn session_from_runtime_dir(
    uid: u32,
    sockets: Option<&[String]>,
    root_env: &BTreeMap<String, String>,
) -> Option<SessionEnv> {
    let sockets = sockets?;
    let dir = format!("/run/user/{uid}");
    let mut env = SessionEnv::new();
    env.insert("XDG_RUNTIME_DIR".to_string(), dir.clone());
    if sockets.iter().any(|name| name == "bus") {
        env.insert(
            "DBUS_SESSION_BUS_ADDRESS".to_string(),
            format!("unix:path={dir}/bus"),
        );
    }
    if let Some(wayland) = sockets.iter().find(|name| name.starts_with("wayland-")) {
        env.insert("WAYLAND_DISPLAY".to_string(), wayland.clone());
    }
    for key in ["DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"] {
        if let Some(value) = root_env.get(key) {
            env.insert(key.to_string(), value.clone());
        }
    }
    Some(env)
}

/// [1.4] The real uid of `pid` (Linux `/proc`).
#[cfg(target_os = "linux")]
pub(crate) fn proc_uid(pid: u32) -> Option<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status
        .lines()
        .find(|line| line.starts_with("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// [1.4] The parent pid of `pid` (Linux `/proc`).
#[cfg(target_os = "linux")]
pub(crate) fn proc_ppid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and parentheses: fields resume
    // after the last `)`.
    let tail = &stat[stat.rfind(')')? + 1..];
    tail.split_whitespace().nth(1)?.parse().ok()
}

/// [1.4] A process's environment blob (Linux `/proc`).
#[cfg(target_os = "linux")]
pub(crate) fn proc_environ(pid: u32) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(target_os = "linux")]
fn proc_chain() -> (Vec<ProcStep>, BTreeMap<u32, String>) {
    let mut steps = Vec::new();
    let mut environ = BTreeMap::new();
    let mut pid = std::process::id();
    for _ in 0..64 {
        let Some(uid) = proc_uid(pid) else { break };
        steps.push(ProcStep { pid, uid });
        if let Some(text) = proc_environ(pid) {
            environ.insert(pid, text);
        }
        let Some(ppid) = proc_ppid(pid) else { break };
        if ppid == 0 || ppid == pid {
            break;
        }
        pid = ppid;
    }
    (steps, environ)
}

/// The socket names in `/run/user/<uid>`, or `None` when the directory is
/// missing or owned by someone else.
#[cfg(target_os = "linux")]
fn runtime_dir_sockets(uid: u32) -> Option<Vec<String>> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = Path::new("/run/user").join(uid.to_string());
    if std::fs::metadata(&dir).ok()?.uid() != uid {
        return None;
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir).ok()? {
        let Ok(entry) = entry else { continue };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_socket() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Some(names)
}

#[cfg(target_os = "linux")]
fn caller_session(uid: u32, root_env: &BTreeMap<String, String>) -> Option<SessionEnv> {
    let (steps, environ) = proc_chain();
    if let Some(env) = session_from_chain(&steps, &environ)
        && has_display(&env)
    {
        return Some(env);
    }
    let env = session_from_runtime_dir(uid, runtime_dir_sockets(uid).as_deref(), root_env)?;
    has_display(&env).then_some(env)
}

#[cfg(target_os = "macos")]
fn caller_session(_uid: u32, root_env: &BTreeMap<String, String>) -> Option<SessionEnv> {
    resolve_launcher(
        "launchctl",
        root_env.get("PATH").map(String::as_str),
        "/bin/launchctl",
    )?;
    Some(
        root_env
            .iter()
            .filter(|(key, _)| SESSION_KEYS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn caller_session(_uid: u32, _root_env: &BTreeMap<String, String>) -> Option<SessionEnv> {
    None
}

#[cfg(not(unix))]
fn caller_session(_uid: u32, _root_env: &BTreeMap<String, String>) -> Option<SessionEnv> {
    None
}

/// [2.2] Decide the launch route from the euid and the environment alone;
/// `session` supplies the caller's session variables.
pub(crate) fn route(
    euid: u32,
    env: &BTreeMap<String, String>,
    session: impl FnOnce(u32, &BTreeMap<String, String>) -> Option<SessionEnv>,
) -> Route {
    match caller_from(euid, env) {
        Some(caller) => {
            let session = session(caller.uid, env);
            Route::Handoff { caller, session }
        }
        None => Route::Direct {
            gui: gui_session(
                env.get("DISPLAY").map(String::as_str),
                env.get("WAYLAND_DISPLAY").map(String::as_str),
            ),
        },
    }
}

/// [`route`] for this process (reads `/proc` and the passwd database when the
/// caller is sudo).
pub(crate) fn current_route() -> Route {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    #[cfg(unix)]
    {
        let euid = crate::transport::current_uid().unwrap_or(0);
        route(euid, &env, caller_session)
    }
    #[cfg(not(unix))]
    {
        Route::Direct {
            gui: gui_session(None, None),
        }
    }
}

fn no_session_note(caller: &Caller) -> String {
    format!(
        "could not locate the graphical session of {} (no DISPLAY/WAYLAND_DISPLAY in its \
         environment or runtime directory) — open the console URL manually",
        caller.who()
    )
}

pub(crate) fn no_session_warning(caller: &Caller) -> String {
    format!("{WARNING_PREFIX}{}", no_session_note(caller))
}

/// [2.1] Absolute launcher path from the caller's `PATH`; only regular files
/// are accepted, and the fixed default is the last resort.
pub(crate) fn resolve_launcher(name: &str, path: Option<&str>, fallback: &str) -> Option<PathBuf> {
    if let Some(path) = path {
        for dir in path.split(':').filter(|dir| dir.starts_with('/')) {
            let candidate = Path::new(dir).join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let fallback = Path::new(fallback);
    fallback.is_file().then(|| fallback.to_path_buf())
}

/// The passwd identity variables of the caller: `HOME` / `USER` / `LOGNAME` /
/// `SHELL` from the passwd record.
#[cfg(unix)]
fn identity_env(caller: &Caller) -> Result<SessionEnv> {
    let by_uid = || crate::config::resolve_user_identity(&caller.uid.to_string());
    // Trust `SUDO_UID` over a possibly stale `SUDO_USER`: a name that
    // resolves to another account must not lend its home directory.
    let user = match caller.name.as_deref() {
        Some(name) => crate::config::resolve_user_identity(name)
            .ok()
            .filter(|user| user.uid == caller.uid)
            .map_or_else(by_uid, Ok),
        None => by_uid(),
    }
    .with_context(|| format!("could not resolve the passwd record of uid {}", caller.uid))?;
    let mut env = SessionEnv::new();
    env.insert("HOME".to_string(), user.home.to_string_lossy().into_owned());
    env.insert("USER".to_string(), user.name.clone());
    env.insert("LOGNAME".to_string(), user.name.clone());
    env.insert(
        "SHELL".to_string(),
        user.shell.to_string_lossy().into_owned(),
    );
    Ok(env)
}

/// [2.1] Whether the handoff launch has to switch identity through sudo.
/// Root always does; a same-uid caller (unit tests, a non-root invocation
/// that somehow reached this path) spawns directly.
pub(crate) fn needs_sudo(euid: u32, target_uid: u32) -> bool {
    euid != target_uid
}

/// [2.1] The handoff launch argv: `sudo -n -u '#<uid>' -- env K=V… <launcher>
/// <url>` (D6). `env` is a `BTreeMap`, so the `K=V` order is stable.
pub(crate) fn handoff_argv(
    sudo: &Path,
    uid: u32,
    env: &SessionEnv,
    launcher: &Path,
    url: &str,
) -> (PathBuf, Vec<String>) {
    let mut args = vec![
        "-n".to_string(),
        "-u".to_string(),
        format!("#{uid}"),
        "--".to_string(),
        "env".to_string(),
    ];
    args.extend(env.iter().map(|(key, value)| format!("{key}={value}")));
    args.push(launcher.to_string_lossy().into_owned());
    args.push(url.to_string());
    (sudo.to_path_buf(), args)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_as_caller(caller: &Caller, session: &SessionEnv, url: &str) -> Result<()> {
    let launcher = resolve_launcher(
        "xdg-open",
        session.get("PATH").map(String::as_str),
        DEFAULT_LAUNCHER,
    )
    .context("the caller has no usable xdg-open launcher")?;
    let mut env = session.clone();
    env.extend(identity_env(caller)?);
    let euid = crate::transport::current_uid().unwrap_or(0);
    if needs_sudo(euid, caller.uid) {
        let sudo = resolve_launcher("sudo", std::env::var("PATH").ok().as_deref(), DEFAULT_SUDO)
            .context("sudo is not available")?;
        let (program, args) = handoff_argv(&sudo, caller.uid, &env, &launcher, url);
        let mut cmd = std::process::Command::new(program);
        cmd.args(args);
        cmd.env_clear();
        run_launcher(cmd, url)
    } else {
        launch_direct(&launcher, &env, url)
    }
}

/// Spawn without switching identity (non-root path); the environment is
/// exactly what was passed, never the caller's full environment.
#[cfg(all(unix, not(target_os = "macos")))]
fn launch_direct(launcher: &Path, env: &SessionEnv, url: &str) -> Result<()> {
    let mut cmd = std::process::Command::new(launcher);
    cmd.arg(url);
    cmd.env_clear();
    for (key, value) in env {
        cmd.env(key, value);
    }
    run_launcher(cmd, url)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn run_launcher(mut cmd: std::process::Command, url: &str) -> Result<()> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd
        .status()
        .with_context(|| format!("could not start {program} for {url}"))?;
    if !status.success() {
        bail!("the browser launcher exited with {status}");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_as_caller(caller: &Caller, session: &SessionEnv, url: &str) -> Result<()> {
    let path = session.get("PATH").map(String::as_str);
    let launchctl = resolve_launcher("launchctl", path, "/bin/launchctl")
        .context("launchctl is unavailable")?;
    let open = resolve_launcher("open", path, DEFAULT_LAUNCHER)
        .context("the system `open` launcher is unavailable")?;
    let identity = identity_env(caller)?;
    let mut cmd = std::process::Command::new(launchctl);
    cmd.arg("asuser")
        .arg(caller.uid.to_string())
        .arg(open)
        .arg(url);
    cmd.env_clear();
    for (key, value) in session.iter().chain(identity.iter()) {
        cmd.env(key, value);
    }
    let status = cmd
        .status()
        .with_context(|| format!("could not start launchctl for {url}"))?;
    if !status.success() {
        bail!("the browser launcher exited with {status}");
    }
    Ok(())
}

#[cfg(not(unix))]
fn launch_as_caller(caller: &Caller, _session: &SessionEnv, _url: &str) -> Result<()> {
    bail!(
        "handing the browser back to uid {} is not supported on this platform",
        caller.uid
    )
}

/// [2.2] Launch on the decided route: the legacy launcher, or the caller's.
pub(crate) fn launch_routed(route: &Route, url: &str) -> Result<()> {
    match route {
        Route::Direct { .. } => launch_browser(url),
        Route::Handoff {
            caller,
            session: Some(session),
        } => launch_as_caller(caller, session, url),
        Route::Handoff {
            caller,
            session: None,
        } => bail!("{}", no_session_note(caller)),
    }
}

/// `GET /api/health` on the console port, short timeout. Public endpoint, no
/// token involved (webui auth is independent of `/v1`).
pub(crate) fn webui_health(base: &str) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_per_call(Some(Duration::from_secs(2)))
        .build()
        .into();
    let resp = agent
        .get(&format!("{base}/api/health"))
        .call()
        .map_err(|e| anyhow::anyhow!("webui unreachable: {e}"))?;
    if (200..300).contains(&resp.status().as_u16()) {
        Ok(())
    } else {
        bail!("webui health returned {}", resp.status().as_u16())
    }
}

/// Poll [`webui_health`] until the console answers or `budget` elapses.
pub(crate) fn wait_ready(base: &str, budget: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        match webui_health(base) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let elapsed = started.elapsed();
                if elapsed >= budget {
                    return Err(e);
                }
                std::thread::sleep(HEALTH_POLL.min(budget.saturating_sub(elapsed)));
            }
        }
    }
}

/// The two trailing arguments of the Windows launcher: an empty window title
/// first, then the quoted URL. `start` takes its first quoted argument as the
/// window title, so passing the URL alone opens a console window titled with
/// the URL instead of the browser (control-plane spec: 空标题在前).
///
/// `raw_arg` is required on the caller side: `Command::args` would escape the
/// empty quotes again (`"\"\""`), which `start` reads as a title of `""`.
/// A pure function only because `Command::get_args` does not echo raw args, so
/// this is the only way to assert the Windows argument construction off-Windows.
#[cfg(any(windows, test))]
pub(crate) fn windows_start_tail(url: &str) -> [String; 2] {
    ["\"\"".to_string(), format!("\"{url}\"")]
}

/// Platform browser launcher. Returns the command for diagnostics/tests.
pub(crate) fn browser_command(url: &str) -> std::process::Command {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        cmd.arg(url);
        cmd
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start"]);
        // Raw args: `start` treats the first quoted argument as the window
        // title (an empty one for us) and `args` would re-escape the quotes.
        for arg in windows_start_tail(url) {
            cmd.raw_arg(arg);
        }
        cmd
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(url);
        cmd
    }
}

/// Launch the system browser and wait for the launcher to exit. A launcher
/// that starts but fails (e.g. no handler) is an error too.
pub(crate) fn launch_browser(url: &str) -> Result<()> {
    launch_browser_with(url, StdioInheritance::Inherit)
}

/// How the launcher's own output is routed. `ak dev` owns the terminal (state
/// lines plus program passthrough), so its launch path must not add bytes:
/// `xdg-open` can print things like "Opening in existing browser session."
/// which would otherwise land in the dev run's stdio (add-dev-webui:
/// 单程序 stdio 直通不变). The daemon CLI keeps the inherited streams.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StdioInheritance {
    Inherit,
    Silent,
}

/// The one launch path: same command construction and same exit-status check
/// for every caller, differing only in where the launcher's streams point, so
/// a failed launch is still detected when the output is silenced.
fn launch_browser_with(url: &str, stdio: StdioInheritance) -> Result<()> {
    let mut cmd = browser_command(url);
    configure_stdio(&mut cmd, stdio);
    run_configured_launcher(cmd, url)
}

/// Route the launcher's streams: `Silent` gives it `/dev/null` for all three
/// (nothing it prints or reads can touch the dev run's terminal).
fn configure_stdio(cmd: &mut std::process::Command, stdio: StdioInheritance) {
    if stdio == StdioInheritance::Silent {
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    }
}

/// Wait for an already-configured launcher and map its exit status (the
/// platform `run_launcher` cannot carry this: it is unix-only and names the
/// program in its message).
fn run_configured_launcher(mut cmd: std::process::Command, url: &str) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("could not start the system browser for {url}"))?;
    if !status.success() {
        bail!("the browser launcher exited with {status}");
    }
    Ok(())
}

/// Whether this process can reach a graphical session at all, read from the
/// environment of the running process (not of a caller). `ak dev` uses this
/// to skip the browser-open attempt silently in a headless session, where
/// trying would only produce noise around a URL that is already printed.
pub(crate) fn gui_available() -> bool {
    gui_session(
        std::env::var("DISPLAY").ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
    )
}

/// The `ak: warning:` line `ak dev` prints when it skips the browser open
/// because the session is headless: exactly one line, the same prefix as every
/// other dev degradation, and no effect on the run or its exit code
/// (foreground-run spec: 无图形会话时说明原因).
pub(crate) fn dev_no_gui_hint() -> String {
    format!("{WARNING_PREFIX}{DEV_NO_GUI_HINT}")
}

/// Open one URL in the system browser: the plain launch path for a caller
/// that already runs as the session user. `ak dev` refuses elevation at its
/// entry, so it never needs the sudo handoff of [`launch_routed`]; this is the
/// whole browser side effect without the caller/session machinery.
///
/// A missing graphical session is not a failure of the run — it is reported
/// so the caller can keep the URL and say why nothing was opened. The
/// launcher runs with null streams: the dev host owns the terminal, so no
/// launcher byte may reach its stdout/stderr (only the caller's own warning
/// does, and only once).
pub(crate) fn open_url(url: &str) -> Result<()> {
    if !gui_available() {
        bail!("{NO_GUI_HINT}");
    }
    launch_browser_with(url, StdioInheritance::Silent)
}

/// The shell's `open` target: the full launch URL on success, or the hint to
/// print while keeping the shell alive.
pub(crate) fn shell_target(status: &WebuiStatus) -> std::result::Result<String, String> {
    match unavailable_reason(status) {
        Some(reason) => Err(format!("{}\n{reason}", shell_hint(&status.url))),
        None => Ok(console_url(status)),
    }
}

/// The pre-existing shell wording for an unreachable console (shell-client
/// spec: `open` keeps its hint, including how to enable the console).
pub(crate) fn shell_hint(base: &str) -> String {
    format!(
        "webui not reachable at {base} — enable it in the daemon config \
         (`ak config --set webui.listen={DEFAULT_WEBUI_LISTEN}`) and run \
         `ak config --reload`, then retry"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(auth: &str, token: Option<&str>) -> WebuiStatus {
        WebuiStatus {
            enabled: true,
            serving: true,
            listen: "127.0.0.1:9877".to_string(),
            url: "http://127.0.0.1:9877".to_string(),
            auth: auth.to_string(),
            token: token.map(str::to_string),
        }
    }

    // Panic closures: the decision must not reach a side effect.

    fn no_probe() -> Result<()> {
        panic!("must not probe the console");
    }

    fn no_launch() -> Result<()> {
        panic!("must not launch a browser");
    }

    fn ok_probe() -> Result<()> {
        Ok(())
    }

    fn ok_launch() -> Result<()> {
        Ok(())
    }

    fn direct(gui: bool) -> Route {
        Route::Direct { gui }
    }

    /// Not enabled / not serving are exit 1 decisions carrying the repair
    /// command, and `Unavailable` has no URL field to print.
    #[test]
    fn unavailable_console_fails_with_the_repair_command() {
        let mut off = status("auto", None);
        off.enabled = false;
        off.serving = false;
        match plan(&off, WebuiMode::Open, true) {
            Plan::Unavailable { reason } => {
                assert!(reason.contains("not enabled"), "{reason}");
                assert!(
                    reason.contains("ak config --set webui.listen=127.0.0.1:9877"),
                    "{reason}"
                );
                assert!(reason.contains("ak config --reload"), "{reason}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        let mut broken = status("auto", None);
        broken.serving = false;
        match plan(&broken, WebuiMode::Open, true) {
            Plan::Unavailable { reason } => {
                assert!(reason.contains("not serving on 127.0.0.1:9877"), "{reason}");
                assert!(reason.contains("already in use"), "{reason}");
                assert!(reason.contains("ak config --reload"), "{reason}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    /// `--json` reports url/listen/auth/opened and never opens (`opened` is
    /// the constant false: output modes never launch).
    #[test]
    fn json_mode_reports_the_documented_fields() {
        let Plan::Print { line } = plan(&status("auto", Some("abc123")), WebuiMode::Json, false)
        else {
            panic!("--json must be side-effect free");
        };
        let doc: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(doc["url"], "http://127.0.0.1:9877?token=abc123");
        assert_eq!(doc["listen"], "127.0.0.1:9877");
        assert_eq!(doc["auth"], "auto");
        assert_eq!(doc["opened"], false);
        assert!(doc.get("token").is_none(), "no separate token field: {doc}");
    }

    /// Auto mode carries `?token=`, fixed mode does not — for the
    /// `--print-url` output mode.
    #[test]
    fn print_url_carries_the_token_only_in_auto_mode() {
        assert_eq!(
            plan(&status("auto", Some("abc123")), WebuiMode::PrintUrl, true),
            Plan::Print {
                line: "http://127.0.0.1:9877?token=abc123".to_string(),
            }
        );
        assert_eq!(
            plan(&status("token", Some("s3cr3t")), WebuiMode::PrintUrl, true),
            Plan::Print {
                line: "http://127.0.0.1:9877".to_string(),
            }
        );
    }

    /// Default mode decides the full URL (token included in auto mode) and
    /// passes `gui` through untouched.
    #[test]
    fn open_plan_carries_the_full_url_and_gui() {
        assert_eq!(
            plan(&status("auto", Some("abc123")), WebuiMode::Open, true),
            Plan::Open {
                url: "http://127.0.0.1:9877?token=abc123".to_string(),
                gui: true,
            }
        );
        assert_eq!(
            plan(&status("token", None), WebuiMode::Open, false),
            Plan::Open {
                url: "http://127.0.0.1:9877".to_string(),
                gui: false,
            }
        );
    }

    /// Headless: no probe, no launch, one `ak: warning:` line and exit 0.
    #[test]
    fn execute_headless_does_not_probe_or_launch() {
        let (code, notes) = execute(&direct(false), no_probe, no_launch);
        assert_eq!(code, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("ak: warning: "), "{:?}", notes[0]);
        assert!(notes[0].contains("no graphical session"), "{:?}", notes[0]);
        assert!(notes[0].contains("stdout"), "{:?}", notes[0]);
        assert!(!notes[0].contains('\n'), "{:?}", notes[0]);
    }

    /// A probe that never answers is a degradation: exit 0, one warning with
    /// the reason, and no browser launch.
    #[test]
    fn execute_probe_failure_exits_zero_with_one_warning() {
        let (code, notes) = execute(
            &direct(true),
            || Err(anyhow::anyhow!("webui unreachable: connection refused")),
            no_launch,
        );
        assert_eq!(code, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("ak: warning: "), "{:?}", notes[0]);
        assert!(notes[0].contains("not reachable"), "{:?}", notes[0]);
        assert!(notes[0].contains("connection refused"), "{:?}", notes[0]);
        assert!(!notes[0].contains('\n'), "{:?}", notes[0]);
    }

    /// A missing launcher (spawn failure) and a launcher that exits non-zero
    /// are the same degradation: exit 0, exactly one warning with the reason
    /// and the manual fallback.
    #[test]
    fn execute_launch_failure_exits_zero_with_one_warning() {
        let (code, notes) = execute(&direct(true), ok_probe, || {
            Err(anyhow::anyhow!(
                "could not start the system browser for http://127.0.0.1:9877: \
                     No such file or directory"
            ))
        });
        assert_eq!(code, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("ak: warning: "), "{:?}", notes[0]);
        assert!(
            notes[0].contains("could not launch the system browser"),
            "{:?}",
            notes[0]
        );
        assert!(
            notes[0].contains("open the URL on stdout manually"),
            "{:?}",
            notes[0]
        );
        assert!(!notes[0].contains('\n'), "{:?}", notes[0]);

        let (code, notes) = execute(&direct(true), ok_probe, || {
            Err(anyhow::anyhow!(
                "the browser launcher exited with exit status: 4"
            ))
        });
        assert_eq!(code, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("the browser launcher exited with"),
            "{:?}",
            notes[0]
        );
        assert!(!notes[0].contains('\n'), "{:?}", notes[0]);
    }

    /// Success is silent: stderr is empty and the code is 0.
    #[test]
    fn execute_success_is_silent() {
        let (code, notes) = execute(&direct(true), ok_probe, ok_launch);
        assert_eq!(code, 0);
        assert!(notes.is_empty(), "{notes:?}");
    }

    /// The headless decision reads DISPLAY/WAYLAND_DISPLAY (unix) and is
    /// always GUI-capable elsewhere.
    #[test]
    fn gui_session_reads_display_and_wayland() {
        if cfg!(all(unix, not(target_os = "macos"))) {
            assert!(!gui_session(None, None));
            assert!(!gui_session(Some(""), Some("   ")));
            assert!(gui_session(Some(":0"), None));
            assert!(gui_session(None, Some("wayland-0")));
        } else {
            assert!(gui_session(None, None));
        }
    }

    /// `ak dev`'s launch path silences the launcher: all three streams become
    /// `/dev/null`, while the daemon CLI path inherits them (a launcher line
    /// like "Opening in existing browser session." must not reach the dev
    /// run's stdio). Probed through the child's own view of its descriptors.
    #[cfg(target_os = "linux")]
    #[test]
    fn silent_launch_replaces_all_three_streams() {
        let probe = |fd: &str| {
            let mut cmd = std::process::Command::new("sh");
            // `$$` is the shell, whose descriptors are the ones under test.
            let script = format!("test \"$(readlink /proc/$$/fd/{fd})\" = /dev/null");
            cmd.args(["-c", &script]);
            cmd
        };
        for fd in ["0", "1", "2"] {
            let mut silent = probe(fd);
            configure_stdio(&mut silent, StdioInheritance::Silent);
            assert!(
                run_configured_launcher(silent, "http://127.0.0.1:9877").is_ok(),
                "fd {fd} must be /dev/null for the dev launch path"
            );
        }
        // The inherited path is the difference: fd 1 is this harness's own
        // pipe (or terminal), so the same probe fails.
        let mut inherited = probe("1");
        configure_stdio(&mut inherited, StdioInheritance::Inherit);
        assert!(run_configured_launcher(inherited, "http://127.0.0.1:9877").is_err());
    }

    /// The shared wait still reports a failing launcher when its output is
    /// silenced: only stream routing differs, never failure detection.
    #[cfg(unix)]
    #[test]
    fn silent_launch_still_detects_failure() {
        let mut ok = std::process::Command::new("sh");
        ok.args(["-c", "exit 0"]);
        configure_stdio(&mut ok, StdioInheritance::Silent);
        assert!(run_configured_launcher(ok, "http://127.0.0.1:9877").is_ok());

        let mut failing = std::process::Command::new("sh");
        failing.args(["-c", "printf 'noise\\n'; exit 3"]);
        configure_stdio(&mut failing, StdioInheritance::Silent);
        let err = run_configured_launcher(failing, "http://127.0.0.1:9877").unwrap_err();
        assert!(
            err.to_string().contains("the browser launcher exited with"),
            "{err:#}"
        );
    }

    /// 5.1 (shared): the shell target follows the same auto/fixed rule, and a
    /// not-serving console yields the enable/unreachable hint.
    #[test]
    fn shell_target_follows_the_token_mode_and_refuses_when_down() {
        assert_eq!(
            shell_target(&status("auto", Some("abc123"))).unwrap(),
            "http://127.0.0.1:9877?token=abc123"
        );
        assert_eq!(
            shell_target(&status("token", Some("s3cr3t"))).unwrap(),
            "http://127.0.0.1:9877"
        );
        let mut down = status("auto", None);
        down.serving = false;
        let hint = shell_target(&down).unwrap_err();
        assert!(hint.contains("webui not reachable at http://127.0.0.1:9877"));
        assert!(hint.contains("ak config --set webui.listen=127.0.0.1:9877"));
        assert!(hint.contains("ak config --reload"));
    }

    /// The offline hint is the shell's pre-existing wording.
    #[test]
    fn shell_hint_names_the_enable_path_and_default_address() {
        let hint = shell_hint(DEFAULT_WEBUI_URL);
        assert!(hint.contains("webui not reachable at http://127.0.0.1:9877"));
        assert!(hint.contains("ak config --set webui.listen=127.0.0.1:9877"));
        assert!(hint.contains("ak config --reload"));
    }

    /// The readiness budget is bounded: with a zero budget one failed attempt
    /// is enough (no infinite loop), and an unreachable loopback port fails
    /// fast.
    #[test]
    fn wait_ready_is_bounded() {
        let err = wait_ready("http://127.0.0.1:1", Duration::ZERO).unwrap_err();
        assert!(format!("{err:#}").contains("unreachable"), "{err:#}");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn browser_command_uses_xdg_open_with_the_url() {
        let cmd = browser_command("http://127.0.0.1:9877");
        assert_eq!(cmd.get_program(), "xdg-open");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(args, vec!["http://127.0.0.1:9877"]);
    }

    /// macOS passes the complete URL as the only argument of `open`
    /// (control-plane spec: Unix 与 macOS 直接传 URL). macOS-only: no such
    /// target on the development machines.
    #[cfg(target_os = "macos")]
    #[test]
    fn browser_command_uses_open_with_the_url() {
        let cmd = browser_command("http://127.0.0.1:9877?token=abc123");
        assert_eq!(cmd.get_program(), "open");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(args, vec!["http://127.0.0.1:9877?token=abc123"]);
    }

    /// Windows: the empty window title comes first and the URL second, quoted —
    /// so `start` opens the browser instead of a console window titled with
    /// the URL (control-plane spec: Windows 以空标题调用 start). Runs on every
    /// platform, because `get_args` never echoes `raw_arg`.
    #[test]
    fn windows_start_tail_puts_an_empty_title_before_the_quoted_url() {
        let tail = windows_start_tail("http://127.0.0.1:9877/?token=abc123");
        assert_eq!(tail[0], "\"\"");
        assert_eq!(tail[1], "\"http://127.0.0.1:9877/?token=abc123\"");
    }

    /// The dev headless hint is exactly one `ak: warning:` line, names both
    /// session variables, says the browser was not opened and points at the
    /// dev URL printed above on stderr (never stdout: that is `ak webui`).
    #[test]
    fn dev_headless_hint_is_one_warning_line_pointing_above() {
        let hint = dev_no_gui_hint();
        assert!(hint.starts_with(WARNING_PREFIX), "{hint:?}");
        assert!(!hint.contains('\n') && !hint.contains('\r'), "{hint:?}");
        assert!(hint.contains("DISPLAY"), "{hint:?}");
        assert!(hint.contains("WAYLAND_DISPLAY"), "{hint:?}");
        assert!(hint.contains("browser was not opened"), "{hint:?}");
        assert!(hint.contains("dev webui URL above"), "{hint:?}");
        assert!(!hint.contains("stdout"), "{hint:?}");
    }

    // -- handoff (handoff-webui-browser) ------------------------------------

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    /// 1.1: only sudo hands off — euid 0 with a non-zero `SUDO_UID`.
    #[test]
    fn caller_detection_accepts_only_sudo() {
        let sudo = env(&[
            ("SUDO_UID", "1000"),
            ("SUDO_GID", "1000"),
            ("SUDO_USER", "ada"),
        ]);
        assert_eq!(caller_from(1000, &sudo), None, "non-root is never a caller");

        assert_eq!(caller_from(0, &env(&[("HOME", "/root")])), None);
        assert_eq!(caller_from(0, &env(&[("SUDO_UID", "0")])), None);

        let caller = caller_from(0, &sudo).expect("sudo must hand off");
        assert_eq!(caller.uid, 1000);
        assert_eq!(caller.gid, Some(1000));
        assert_eq!(caller.name.as_deref(), Some("ada"));
    }

    /// 1.2: the first non-root ancestor wins, only whitelisted keys survive,
    /// and a broken chain or unreadable environ yields `None`.
    #[test]
    fn session_from_chain_skips_root_ancestors_and_keeps_the_whitelist() {
        let steps = [
            ProcStep { pid: 10, uid: 0 },
            ProcStep { pid: 20, uid: 0 },
            ProcStep { pid: 30, uid: 1000 },
            ProcStep { pid: 40, uid: 1001 },
        ];
        let mut environ = BTreeMap::new();
        environ.insert(10, "DISPLAY=:0\0HOME=/root".to_string());
        environ.insert(
            30,
            "WAYLAND_DISPLAY=wayland-0\0XDG_RUNTIME_DIR=/run/user/1000\0SECRET_KEY=nope"
                .to_string(),
        );
        environ.insert(40, "DISPLAY=:99".to_string());

        let session = session_from_chain(&steps, &environ).expect("caller env");
        assert_eq!(session["WAYLAND_DISPLAY"], "wayland-0");
        assert_eq!(session["XDG_RUNTIME_DIR"], "/run/user/1000");
        assert!(!session.contains_key("SECRET_KEY"), "{session:?}");
        assert!(!session.contains_key("HOME"), "{session:?}");
        assert!(
            !session.contains_key("DISPLAY"),
            "stopped at the wrong pid: {session:?}"
        );

        assert_eq!(
            session_from_chain(&[ProcStep { pid: 1, uid: 0 }], &environ),
            None
        );
        assert_eq!(
            session_from_chain(
                &[
                    ProcStep { pid: 10, uid: 0 },
                    ProcStep { pid: 30, uid: 1000 },
                ],
                &BTreeMap::new(),
            ),
            None,
            "an unreadable environ falls back to the runtime dir"
        );
        assert_eq!(session_from_chain(&[], &environ), None);
    }

    /// 1.3: bus + wayland sockets, wayland only, and a missing directory.
    #[test]
    fn runtime_dir_fallback_derives_bus_and_wayland() {
        let root_env = env(&[
            ("DISPLAY", ":0"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
            ("SECRET_KEY", "nope"),
        ]);
        let sockets = vec!["bus".to_string(), "wayland-0".to_string()];
        let session = session_from_runtime_dir(1000, Some(&sockets), &root_env).expect("dir");
        assert_eq!(session["XDG_RUNTIME_DIR"], "/run/user/1000");
        assert_eq!(
            session["DBUS_SESSION_BUS_ADDRESS"],
            "unix:path=/run/user/1000/bus"
        );
        assert_eq!(session["WAYLAND_DISPLAY"], "wayland-0");
        assert_eq!(session["DISPLAY"], ":0");
        assert_eq!(session["XDG_CURRENT_DESKTOP"], "GNOME");
        assert!(!session.contains_key("SECRET_KEY"), "{session:?}");

        let wayland_only = vec!["wayland-1".to_string()];
        let session =
            session_from_runtime_dir(1000, Some(&wayland_only), &BTreeMap::new()).expect("dir");
        assert_eq!(session["WAYLAND_DISPLAY"], "wayland-1");
        assert!(
            !session.contains_key("DBUS_SESSION_BUS_ADDRESS"),
            "{session:?}"
        );
        assert!(!session.contains_key("DISPLAY"), "{session:?}");

        assert_eq!(session_from_runtime_dir(1000, None, &root_env), None);
    }

    /// 1.4: `/proc` yields our own uid and our parent's uid/environ.
    #[cfg(target_os = "linux")]
    #[test]
    fn proc_exposes_the_parent_uid_and_environ() {
        let me = std::process::id();
        let parent = std::os::unix::process::parent_id();
        assert_eq!(proc_uid(me), crate::transport::current_uid());
        assert!(proc_uid(parent).is_some(), "parent uid");
        assert_eq!(proc_ppid(me), Some(parent));
        let environ = proc_environ(parent).expect("parent environ");
        assert!(
            environ.split('\0').any(|kv| kv.contains('=')),
            "parent environ looks empty"
        );
    }

    /// 3.1: no caller session means no probe, no launch, one warning line,
    /// and exit 0 (never a root launch).
    #[test]
    fn handoff_without_session_warns_once_and_never_launches() {
        let route = Route::Handoff {
            caller: Caller {
                uid: 1000,
                gid: Some(1000),
                name: Some("ada".to_string()),
            },
            session: None,
        };
        let (code, notes) = execute(&route, no_probe, no_launch);
        assert_eq!(code, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("ak: warning: "), "{:?}", notes[0]);
        assert!(notes[0].contains("ada (uid 1000)"), "{:?}", notes[0]);
        assert!(notes[0].contains("graphical session"), "{:?}", notes[0]);
        assert!(!notes[0].contains('\n'), "{:?}", notes[0]);
        assert_eq!(
            route.handoff_without_session().map(|caller| caller.uid),
            Some(1000)
        );
        assert_eq!(direct(true).handoff_without_session(), None);
    }

    /// 2.2: the euid and `SUDO_UID` alone decide the route.
    #[test]
    fn route_dispatches_the_four_paths() {
        let sudo = env(&[("SUDO_UID", "1000"), ("SUDO_USER", "ada")]);
        let root_shell = env(&[("HOME", "/root")]);

        fn forbidden(_: u32, _: &BTreeMap<String, String>) -> Option<SessionEnv> {
            panic!("a direct route must not look up a caller session")
        }

        let plain = route(1000, &sudo, forbidden);
        assert!(matches!(plain, Route::Direct { .. }), "{plain:?}");
        let root = route(0, &root_shell, forbidden);
        assert!(matches!(root, Route::Direct { .. }), "{root:?}");
        if cfg!(all(unix, not(target_os = "macos"))) {
            assert!(!plain.gui(), "no DISPLAY in a non-root env");
            assert!(!root.gui(), "no DISPLAY in a root env");
        }

        let located = |_: u32, _: &BTreeMap<String, String>| {
            Some(SessionEnv::from([(
                "WAYLAND_DISPLAY".to_string(),
                "wayland-0".to_string(),
            )]))
        };
        match route(0, &sudo, located) {
            Route::Handoff {
                caller,
                session: Some(session),
            } => {
                assert_eq!(caller.uid, 1000);
                assert_eq!(session["WAYLAND_DISPLAY"], "wayland-0");
            }
            other => panic!("expected a located handoff, got {other:?}"),
        }

        assert_eq!(
            route(0, &sudo, |_, _| None),
            Route::Handoff {
                caller: Caller {
                    uid: 1000,
                    gid: None,
                    name: Some("ada".to_string()),
                },
                session: None,
            }
        );
    }

    /// 2.3: the handoff path judges the graphical session from the caller's
    /// environment, not from root's.
    #[test]
    fn handoff_gui_comes_from_the_caller_not_root() {
        let root_env = env(&[
            ("SUDO_UID", "1000"),
            ("SUDO_USER", "ada"),
            ("HOME", "/root"),
        ]);
        if cfg!(all(unix, not(target_os = "macos"))) {
            assert!(
                !gui_session(
                    root_env.get("DISPLAY").map(String::as_str),
                    root_env.get("WAYLAND_DISPLAY").map(String::as_str)
                ),
                "root has no graphical variables"
            );
        }
        let route = route(0, &root_env, |_, _| {
            Some(SessionEnv::from([(
                "WAYLAND_DISPLAY".to_string(),
                "wayland-0".to_string(),
            )]))
        });
        assert!(route.gui(), "{route:?}");
    }

    #[cfg(unix)]
    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ak-webui-open-{tag}-{}", std::process::id()))
    }

    /// 2.1: the identity variables come from the passwd record, keyed by uid.
    #[cfg(unix)]
    #[test]
    fn identity_vars_come_from_passwd() {
        let uid = crate::transport::current_uid().expect("unix uid");
        let env = identity_env(&Caller {
            uid,
            gid: None,
            name: None,
        })
        .expect("current user has a passwd record");
        for key in ["HOME", "USER", "LOGNAME", "SHELL"] {
            assert!(
                env.get(key).is_some_and(|value| !value.is_empty()),
                "{key}: {env:?}"
            );
        }
    }

    /// 2.1: the handoff argv puts sudo first, forces its uid argument, passes
    /// the whitelisted environment as stable `K=V` pairs through `env`, and
    /// ends with the absolute launcher and the URL (D6).
    #[test]
    fn handoff_argv_uses_sudo_env_and_ends_with_launcher_and_url() {
        assert!(needs_sudo(0, 1000));
        assert!(!needs_sudo(1000, 1000));

        let env = env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("DISPLAY", ":0"),
            ("HOME", "/home/ada"),
        ]);
        let (program, args) = handoff_argv(
            Path::new("/usr/bin/sudo"),
            1000,
            &env,
            Path::new("/usr/bin/xdg-open"),
            "http://127.0.0.1:9877?token=abc123",
        );
        assert_eq!(program, PathBuf::from("/usr/bin/sudo"));
        assert_eq!(
            args,
            vec![
                "-n",
                "-u",
                "#1000",
                "--",
                "env",
                "DISPLAY=:0",
                "HOME=/home/ada",
                "WAYLAND_DISPLAY=wayland-0",
                "/usr/bin/xdg-open",
                "http://127.0.0.1:9877?token=abc123",
            ]
        );
    }

    /// 2.1: the launcher must be an absolute regular file from the caller's
    /// `PATH`; the fixed default is the last resort.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn resolve_launcher_accepts_only_absolute_regular_files() {
        let dir = temp_dir("resolve");
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("xdg-open");
        std::fs::write(&fake, "#!/bin/sh\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        assert_eq!(
            resolve_launcher("xdg-open", Some(&path), "/nonexistent"),
            Some(fake.clone())
        );

        assert_eq!(
            resolve_launcher("xdg-open", Some("bin"), "/nonexistent"),
            None,
            "relative PATH entries are rejected"
        );
        assert_eq!(
            resolve_launcher("xdg-open", Some("/nonexistent"), &path_of(&fake)),
            Some(fake)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn path_of(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// 2.1: a same-uid caller spawns without sudo; the child keeps its uid,
    /// sees exactly the injected environment (passwd identity included) and
    /// receives the URL argument.
    #[cfg(target_os = "linux")]
    #[test]
    fn handoff_launch_without_sudo_keeps_uid_and_injected_env() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("launch");
        std::fs::create_dir_all(&dir).unwrap();
        let record = dir.join("record");
        let launcher = dir.join("xdg-open");
        let script = format!(
            "#!/bin/sh\n{{ echo \"@uid=$(id -u)\"; echo \"@arg=$1\"; env; }} > '{}'\n",
            record.display()
        );
        std::fs::write(&launcher, script).unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();

        let uid = crate::transport::current_uid().expect("unix uid");
        let user = crate::config::resolve_user_identity(&uid.to_string()).expect("passwd");
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let url = "http://127.0.0.1:9877?token=abc123";
        let session = SessionEnv::from([
            ("DISPLAY".to_string(), ":7".to_string()),
            ("WAYLAND_DISPLAY".to_string(), "wayland-test".to_string()),
            ("PATH".to_string(), path.clone()),
        ]);

        launch_as_caller(
            &Caller {
                uid,
                gid: None,
                name: None,
            },
            &session,
            url,
        )
        .unwrap();

        let text = std::fs::read_to_string(&record).unwrap();
        assert!(text.contains(&format!("@uid={uid}")), "{text}");
        assert!(text.contains(&format!("@arg={url}")), "{text}");
        let expected = [
            "DISPLAY=:7".to_string(),
            "WAYLAND_DISPLAY=wayland-test".to_string(),
            format!("PATH={path}"),
            format!("HOME={}", user.home.display()),
            format!("USER={}", user.name),
            format!("LOGNAME={}", user.name),
            format!("SHELL={}", user.shell.display()),
        ];
        for want in &expected {
            assert!(
                text.lines().any(|line| line == want),
                "missing {want}: {text}"
            );
        }
        // The shell adds a few of its own exported variables; nothing else
        // may reach the child (the caller's full environment is not forwarded).
        let shell_own = ["PWD", "SHLVL", "OLDPWD", "_"];
        for line in text.lines().filter(|line| !line.starts_with('@')) {
            let key = line.split_once('=').map(|(key, _)| key).unwrap_or("");
            assert!(
                expected.iter().any(|want| want == line) || shell_own.contains(&key),
                "unexpected environment entry: {line}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
