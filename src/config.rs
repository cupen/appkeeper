//! Configuration: the unique global daemon config plus per-app deployment
//! config files (`appkeeper.toml`), with layered defaults resolution.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use log::warn;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

/// Resolve `p` against `base` unless it is absolute (or empty).
pub fn resolve_path(p: &Path, base: &Path) -> PathBuf {
    if p.is_absolute() || p.as_os_str().is_empty() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

/// The identifier charset shared by app names, program names and custom
/// action names (glossary 标识符不变量). App names become link file names,
/// program names become log file names, and all three address objects from
/// every panel — so one strict rule covers them all.
pub const NAME_RULE: &str =
    "names may only contain ASCII letters, digits, '_' and '-' ([A-Za-z0-9_-])";

/// The single gate for app names, program names and action names. Dots,
/// spaces, non-ASCII and control characters are rejected; an empty name is
/// rejected. `app.program`-style composite names are therefore never valid
/// identifiers (glossary: they must not be parsed as addressing syntax).
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Built-in action names reserved for custom actions (glossary 动作词表边界:
/// observe-only commands and `apply` are NOT reserved).
pub const RESERVED_ACTIONS: [&str; 6] =
    ["start", "stop", "restart", "signal", "reload", "shutdown"];

/// Action `timeout` when the field is omitted (actions/configuration spec).
pub const DEFAULT_ACTION_TIMEOUT: u64 = 30;

/// A known-domain `${...}` reference in an action command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarRef {
    pub domain: VarDomain,
    /// Program/app name; empty for the daemon domain.
    pub name: String,
    pub field: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarDomain {
    Program,
    App,
    Daemon,
}

/// Fields allowed per domain (`${program.<n>.field}` etc., configuration
/// spec: 动作定义表). Names are NOT checked here — program names are globally
/// unique and cross-program references are allowed.
pub const PROGRAM_VAR_FIELDS: [&str; 5] = ["pid", "state", "app", "work_dir", "log_dir"];
pub const APP_VAR_FIELDS: [&str; 1] = ["path"];
/// `${daemon.socket}` replaced the removed `${daemon.host}` / `${daemon.port}`:
/// the control endpoint is no longer an address you can dial, it is a path
/// you cannot dial at all from a shell.
pub const DAEMON_VAR_FIELDS: [&str; 4] = ["pid", "socket", "log_dir", "app_dir"];

/// Parse the inside of one `${...}`. `None` = the content does not start with
/// a known domain prefix, so it stays verbatim for the shell (e.g. `${HOME}`).
/// `Some(Ok(_))` = a well-formed known-domain variable; `Some(Err(_))` = it
/// looked like a known-domain variable but is malformed (unknown field or
/// missing parts) — rejected at resolve time so typos fail fast.
pub fn parse_var_ref(content: &str) -> Option<Result<VarRef, String>> {
    let parts: Vec<&str> = content.split('.').collect();
    let known = |field: &str, fields: &[&str]| fields.contains(&field);
    match parts.as_slice() {
        ["program", name, field] if known(field, &PROGRAM_VAR_FIELDS) => Some(Ok(VarRef {
            domain: VarDomain::Program,
            name: (*name).to_string(),
            field: (*field).to_string(),
        })),
        ["app", name, field] if known(field, &APP_VAR_FIELDS) => Some(Ok(VarRef {
            domain: VarDomain::App,
            name: (*name).to_string(),
            field: (*field).to_string(),
        })),
        ["daemon", field] if known(field, &DAEMON_VAR_FIELDS) => Some(Ok(VarRef {
            domain: VarDomain::Daemon,
            name: String::new(),
            field: (*field).to_string(),
        })),
        ["program", _, _] | ["app", _, _] => Some(Err(format!(
            "unknown variable field (allowed: program.<name>.{{{}}}, app.<name>.{{{}}}, daemon.{{{}}})",
            PROGRAM_VAR_FIELDS.join(", "),
            APP_VAR_FIELDS.join(", "),
            DAEMON_VAR_FIELDS.join(", ")
        ))),
        ["daemon", _] => Some(Err(format!(
            "unknown variable field (allowed: daemon.{{{}}})",
            DAEMON_VAR_FIELDS.join(", ")
        ))),
        ["program"] | ["app"] | ["daemon"] | ["program", _] | ["app", _] => Some(Err(
            "incomplete variable reference (e.g. ${program.<name>.pid} or ${daemon.pid})".into(),
        )),
        _ => None,
    }
}

/// Extract the inside text of every `${...}` occurrence (no nesting: the
/// first `}` closes the reference).
fn extract_var_texts(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                out.push(&after[..end]);
                rest = &after[end + 1..];
            }
            None => break, // unterminated: shell's problem, left verbatim
        }
    }
    out
}

/// Known-domain variables in `cmd` whose text is malformed, for the
/// resolve-time check (configuration spec: 未知动作变量被拒绝).
pub fn unknown_action_vars(cmd: &str) -> Vec<String> {
    extract_var_texts(cmd)
        .into_iter()
        .filter_map(|raw| {
            parse_var_ref(raw).and_then(|r| r.err().map(|e| format!("${{{raw}}}: {e}")))
        })
        .collect()
}

/// Replace known-domain `${...}` variables via `resolve`; unknown-domain
/// `${...}` stays verbatim for the shell (user's `${HOME}` is untouched).
/// A known-domain reference resolving to `None` (e.g. the pid of a stopped
/// program) becomes the empty string.
pub fn substitute_vars(cmd: &str, resolve: impl Fn(&VarRef) -> Option<String>) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut rest = cmd;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        out.push_str(&rest[..start]);
        match after.find('}') {
            Some(end) => {
                let raw = &after[..end];
                match parse_var_ref(raw) {
                    Some(Ok(r)) => out.push_str(&resolve(&r).unwrap_or_default()),
                    _ => {
                        // Unknown domain or malformed: hand the text to the shell.
                        out.push_str("${");
                        out.push_str(raw);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str("${");
                out.push_str(after);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Split a command line into argv using shell word rules (whitespace split,
/// quote awareness). We never invoke a shell — no pipes/variables/redirects.
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in line.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Windows `canonicalize` yields verbatim (`\\?\C:\...`) paths; strip the
/// prefix from plain drive paths so generated configs stay readable (the
/// result is still absolute). Shared by the registry's scaffold renderer and
/// the declaration renderer.
pub(crate) fn display_absolute(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.as_os_str().to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
                return PathBuf::from(rest.to_string());
            }
        }
    }
    p
}

/// Resolve a command's first token into an absolute executable path
/// (cli-revamp D7; add-compose-up D2 passes the CALLER's PATH): a token
/// containing a path separator is canonicalized (with an existence check), a
/// bare name is looked up on `caller_path` — `None` falls back to the process
/// `PATH` (unix: first entry with an execute bit; windows: as-is then
/// `PATHEXT` expansion). The resolved absolute path is what gets frozen into
/// the generated config, so the daemon's spawn environment cannot change the
/// meaning.
pub fn resolve_command_on(caller_path: Option<&std::ffi::OsStr>, first: &str) -> Result<PathBuf> {
    if first.trim().is_empty() {
        bail!("the command is empty");
    }
    let has_sep = first.contains('/') || first.contains(std::path::MAIN_SEPARATOR);
    if has_sep {
        let p = Path::new(first);
        return p
            .canonicalize()
            .map(display_absolute)
            .with_context(|| format!("cannot resolve command {first:?} (no such executable)"));
    }
    lookup_on_path(caller_path, first).with_context(|| {
        format!(
            "cannot find {first:?} on PATH (use an absolute or relative path, \
             or make sure it is installed)"
        )
    })
}

/// Look a bare command name up on the given `PATH` (`None` = the process env).
#[cfg(unix)]
fn lookup_on_path(caller_path: Option<&std::ffi::OsStr>, name: &str) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let owned;
    let path = match caller_path {
        Some(p) => p,
        None => {
            owned = std::env::var_os("PATH").unwrap_or_default();
            &owned
        }
    };
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let cand = dir.join(name);
        let Ok(md) = std::fs::metadata(&cand) else {
            continue;
        };
        if md.is_file() && md.permissions().mode() & 0o111 != 0 {
            return Ok(display_absolute(cand));
        }
    }
    bail!("{name:?} was not found on PATH")
}

/// Windows: try the name verbatim, then each `PATHEXT` extension.
#[cfg(windows)]
fn lookup_on_path(caller_path: Option<&std::ffi::OsStr>, name: &str) -> Result<PathBuf> {
    let owned;
    let path = match caller_path {
        Some(p) => p,
        None => {
            owned = std::env::var_os("PATH").unwrap_or_default();
            &owned
        }
    };
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let has_ext = Path::new(name)
        .extension()
        .map(|e| !e.is_empty())
        .unwrap_or(false);
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let direct = dir.join(name);
        if direct.is_file() {
            return Ok(display_absolute(direct));
        }
        if !has_ext {
            for ext in &exts {
                let cand = dir.join(format!("{name}{ext}"));
                if cand.is_file() {
                    return Ok(display_absolute(cand));
                }
            }
        }
    }
    bail!("{name:?} was not found on PATH")
}

/// Render `command args...` as one single-line command the quote-aware
/// splitter ([`split_command`]) turns back into the same argv (paths/args
/// containing whitespace get double-quoted; embedded quotes cannot be
/// represented). Shared by the scaffold renderer and the declaration renderer
/// (add-compose-up D2) so both produce byte-identical snapshots.
pub fn render_single_line_command(command: &str, args: &[String]) -> Result<String> {
    let mut parts = Vec::with_capacity(args.len() + 1);
    for s in std::iter::once(command).chain(args.iter().map(|s| s.as_str())) {
        if s.contains('"') {
            bail!(
                "cannot represent {s:?} in a single-line command (quote character); \
                 edit the generated config by hand"
            );
        }
        if s.chars().any(|c| c.is_whitespace()) {
            parts.push(format!("\"{s}\""));
        } else {
            parts.push(s.to_string());
        }
    }
    Ok(parts.join(" "))
}

/// Parse human-friendly sizes: "10MB", "512KB", "1GB" or plain bytes.
pub fn parse_size(s: &str) -> Result<u64> {
    let t = s.trim();
    let (num, mult) = if let Some(n) = t.strip_suffix("GB") {
        (n, 1024u64.pow(3))
    } else if let Some(n) = t.strip_suffix("MB") {
        (n, 1024u64.pow(2))
    } else if let Some(n) = t.strip_suffix("KB") {
        (n, 1024)
    } else {
        (t, 1)
    };
    let n: u64 = num
        .trim()
        .parse()
        .with_context(|| format!("invalid size {s:?}"))?;
    n.checked_mul(mult)
        .with_context(|| format!("size {s:?} overflows u64 bytes"))
}

/// Parse an in-memory log-buffer budget: the same size syntax as [`parse_size`]
/// (KB/MB/GB in 1024 steps, or plain bytes), but the value MUST be > 0
/// (configuration spec: 日志缓冲字节上限配置).
pub fn parse_log_buffer_size(s: &str) -> Result<u64> {
    let bytes = parse_size(s).with_context(|| format!("invalid log_buffer_size {s:?}"))?;
    if bytes == 0 {
        bail!("log_buffer_size must be > 0, got {s:?}");
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// restart policy
// ---------------------------------------------------------------------------

/// The single startup/restart policy field (`restart`), docker literal
/// semantics: `no | on-failure | always | unless-stopped`. Deserialization is
/// tolerant (a boolean `false` reads as `no`, `true` as `always`; the legacy
/// literal `never` reads as `no`); serialization always writes the canonical
/// literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartPolicy {
    No,
    OnFailure,
    Always,
    UnlessStopped,
}

/// Built-in default when no layer sets `restart` (four-layer cascade to the
/// bottom == `no`, docker-aligned; the out-of-the-box supervised experience
/// is guided by the `config --init` template's explicit `restart = "always"`).
pub const DEFAULT_RESTART: RestartPolicy = RestartPolicy::No;

impl RestartPolicy {
    /// The canonical docker literal.
    pub fn as_str(self) -> &'static str {
        match self {
            RestartPolicy::No => "no",
            RestartPolicy::OnFailure => "on-failure",
            RestartPolicy::Always => "always",
            RestartPolicy::UnlessStopped => "unless-stopped",
        }
    }

    /// Daemon-start / apply-new-program pull-up decision. `no` never pulls up;
    /// `always` and `on-failure` pull up; `unless-stopped` pulls up only when
    /// there is no persisted "user stopped" record for the program.
    pub fn pulls_up(self, user_stopped: bool) -> bool {
        match self {
            RestartPolicy::No => false,
            RestartPolicy::OnFailure | RestartPolicy::Always => true,
            RestartPolicy::UnlessStopped => !user_stopped,
        }
    }

    /// Steady-state restart decision after an exit. `code` is `None` for a
    /// signal-killed child (counts as a failure). `expected` is the
    /// `exit_codes` list used by `on-failure`.
    pub fn restarts_on_exit(self, code: Option<i32>, expected: &[i32]) -> bool {
        match self {
            RestartPolicy::No => false,
            RestartPolicy::Always | RestartPolicy::UnlessStopped => true,
            RestartPolicy::OnFailure => !matches!(code, Some(c) if expected.contains(&c)),
        }
    }
}

impl fmt::Display for RestartPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for RestartPolicy {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RestartPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = RestartPolicy;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "one of \"no\", \"on-failure\", \"always\", \"unless-stopped\" (or a boolean)",
                )
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                b: bool,
            ) -> std::result::Result<RestartPolicy, E> {
                // Tolerant: `false` ≡ `no`, `true` ≡ `always`.
                Ok(if b {
                    RestartPolicy::Always
                } else {
                    RestartPolicy::No
                })
            }
            fn visit_str<E: serde::de::Error>(
                self,
                s: &str,
            ) -> std::result::Result<RestartPolicy, E> {
                parse_restart_literal(s).map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}

/// Parse one `restart` literal (shared by the config deserializer and the CLI
/// `--restart=<literal>` flag). The legacy literal `never` is accepted as a
/// deprecated alias of `no`.
pub fn parse_restart_literal(s: &str) -> std::result::Result<RestartPolicy, String> {
    match s.trim() {
        "no" | "never" => Ok(RestartPolicy::No),
        "on-failure" => Ok(RestartPolicy::OnFailure),
        "always" => Ok(RestartPolicy::Always),
        "unless-stopped" => Ok(RestartPolicy::UnlessStopped),
        other => Err(format!(
            "invalid restart policy {other:?} (expected no | on-failure | always | unless-stopped)"
        )),
    }
}

/// Strict CLI `--restart` literal: only the four canonical docker values (the
/// legacy `never` alias is a config-read compatibility, not a write-side
/// spelling — all write paths emit the new literal).
pub fn parse_restart_cli(s: &str) -> std::result::Result<RestartPolicy, String> {
    match s.trim() {
        "no" => Ok(RestartPolicy::No),
        "on-failure" => Ok(RestartPolicy::OnFailure),
        "always" => Ok(RestartPolicy::Always),
        "unless-stopped" => Ok(RestartPolicy::UnlessStopped),
        other => Err(format!(
            "invalid restart policy {other:?} (expected no | on-failure | always | unless-stopped)"
        )),
    }
}

/// Merge one layer's new `restart` field and the deprecated `autostart` /
/// `autorestart` aliases into a single policy (design D13). `Ok(None)` means
/// the layer sets nothing (the cascade continues to the next layer down).
/// `Err` = the same layer mixes the new and old fields (ambiguous, rejected).
///
/// Mapping rules: `autostart = false` → `no`; `autostart = true` (or absent)
/// plus `autorestart = X` → X (`never` → `no`); `autostart = true` +
/// `autorestart = never` → `no` with a migration warning; `autostart = true`
/// alone keeps the old "pull up at daemon start + restart by default"
/// behavior and maps to `always`.
fn merge_layer_restart(
    label: &str,
    restart: Option<RestartPolicy>,
    autostart: Option<bool>,
    autorestart: Option<RestartPolicy>,
) -> Result<Option<RestartPolicy>> {
    if restart.is_some() && (autostart.is_some() || autorestart.is_some()) {
        bail!(
            "{label}: `restart` cannot be mixed with the deprecated `autostart`/`autorestart` \
             fields in the same layer — migrate to `restart` and drop the old fields"
        );
    }
    if let Some(r) = restart {
        return Ok(Some(r));
    }
    match (autostart, autorestart) {
        (Some(false), _) => Ok(Some(RestartPolicy::No)),
        (_, Some(RestartPolicy::No)) => {
            if autostart == Some(true) {
                warn!(
                    "{label}: `autostart = true` + `autorestart = \"never\"` has no equivalent in \
                     the new model; reading it as `restart = \"no\"` (the program will neither be \
                     pulled up at daemon start nor restarted on exit). Migrate to `restart`."
                );
            }
            Ok(Some(RestartPolicy::No))
        }
        (_, Some(r)) => Ok(Some(r)),
        // autostart = true with no autorestart: preserve the old behavior
        // (pull up at daemon start, restart on exit by default).
        (Some(true), None) => Ok(Some(RestartPolicy::Always)),
        (None, None) => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// daemon config (global only)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonConfig {
    #[serde(default)]
    pub daemon: DaemonSettings,
    #[serde(default, rename = "app-default")]
    pub app_default: Option<AppDefaults>,
    /// Optional `[webui]` section: its mere presence enables the embedded
    /// console (config-driven-webui D1, presence-based — there is no
    /// `enabled` boolean to keep the delete semantics crisp).
    #[serde(default)]
    pub webui: Option<WebuiSettings>,
}

/// Built-in web console listen address (`webui.listen` default).
pub const DEFAULT_WEBUI_LISTEN: &str = "127.0.0.1:9877";

/// The optional `[webui]` section of the daemon config. `listen` selects the
/// console's TCP address; `auth_token` selects the console's own credential.
/// The control plane's credential is a different key: `[daemon] auth_token`,
/// conditional on a `tcp://` socket (tcp-control-endpoint D2). Unknown keys
/// are rejected like everywhere else.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebuiSettings {
    pub listen: String,
    /// Unconfigured or `"auto"` (the reserved default) = the daemon generates
    /// a random token at startup; any other non-empty string = fixed token.
    /// There is no unauthenticated console (add-webui-launch-command D1):
    /// an empty `Some` is a config error, not a way to turn auth off.
    pub auth_token: Option<String>,
}

impl Default for WebuiSettings {
    fn default() -> Self {
        Self {
            listen: DEFAULT_WEBUI_LISTEN.to_string(),
            auth_token: None,
        }
    }
}

/// How the console token is sourced, as expressed by the config (design D9).
/// Token generation itself lives in the daemon (`src/web.rs`), never here:
/// the config only says which mode the console should run in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WebuiTokenMode {
    /// Unconfigured, or the reserved literal `"auto"`: a random token is
    /// generated per daemon run / mode switch (design D4).
    #[default]
    Auto,
    /// A fixed, non-empty token from the config.
    Fixed(String),
}

impl WebuiTokenMode {
    /// The `auth` field `GET /v1/webui` reports (design D2).
    pub fn as_str(&self) -> &'static str {
        match self {
            WebuiTokenMode::Auto => "auto",
            WebuiTokenMode::Fixed(_) => "token",
        }
    }
}

impl WebuiSettings {
    /// The console token mode this section expresses. An empty value is
    /// rejected by validation long before this is consulted, but it is
    /// mapped to `Auto` here rather than `Fixed("")` so it can never become
    /// an "empty credential" by accident.
    pub fn token_mode(&self) -> WebuiTokenMode {
        match self.auth_token.as_deref() {
            None | Some("") | Some("auto") => WebuiTokenMode::Auto,
            Some(token) => WebuiTokenMode::Fixed(token.to_string()),
        }
    }
}

/// The shared `host:port` rule for `webui.listen`: non-empty, a non-empty
/// host part and a port in 1..=65535. Write-time (`config --set`) and
/// load-time (`validate`/`run`/`reload`) use this one gate, so a value
/// accepted by one is accepted by the other.
pub fn validate_listen_addr(s: &str) -> std::result::Result<(), String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("must not be empty (expected host:port)".to_string());
    }
    if t != s {
        return Err(format!(
            "must not have surrounding whitespace, got {s:?} (expected host:port)"
        ));
    }
    let Some((host, port)) = s.rsplit_once(':') else {
        return Err(format!("must be host:port, got {s:?} (missing port)"));
    };
    if host.is_empty() {
        return Err(format!("must be host:port, got {s:?} (missing host)"));
    }
    match port.parse::<u16>() {
        Ok(p) if p > 0 => Ok(()),
        _ => Err(format!(
            "port must be an integer in 1..=65535, got {port:?}"
        )),
    }
}

/// Built-in rotation defaults: 50MB per file, 2 rotated files kept
/// (3 files on disk per stream including the live one).
pub const DEFAULT_LOG_MAX_SIZE: u64 = 50 * 1024 * 1024;
pub const DEFAULT_LOG_ROTATE_KEEP: u32 = 2;

/// Built-in memory log buffer budget per program (stdout + stderr combined):
/// 2MB = 2×1024² bytes (configuration spec: 日志缓冲字节上限配置).
pub const DEFAULT_LOG_BUFFER_SIZE: &str = "2MB";
pub const DEFAULT_LOG_BUFFER_BYTES: u64 = 2 * 1024 * 1024;

/// Fixed absolute default so the log location never depends on where the
/// daemon config lives. `/tmp` is volatile by design (see README); pin an
/// absolute `log_dir` (e.g. `/var/log/appkeeper`) for logs that survive reboots.
fn default_log_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::temp_dir().join("appkeeper").join("logs")
    } else {
        PathBuf::from("/tmp/appkeeper/logs")
    }
}

#[derive(Debug, Clone)]
pub struct DaemonSettings {
    pub log_level: String,
    pub log_dir: PathBuf,
    pub monitor_interval: f64,
    /// The control-plane endpoint: a local IPC path (`/run/appkeeper/<uid>/
    /// ak.sock` on unix, `\\.\pipe\ak-<username>.sock` on Windows) or a
    /// `tcp://host:port` URL (tcp-control-endpoint D1 — the `tcp://` prefix
    /// picks the shape). `host` / `port` used to live here as separate keys;
    /// they are gone because the endpoint is one URL now.
    pub socket: PathBuf,
    /// The control-plane Bearer credential — a CONDITIONAL key
    /// (tcp-control-endpoint D2): required (non-empty) when `socket` is
    /// `tcp://`, and MUST NOT be set on a path-form socket (a local IPC
    /// endpoint has no application credential; the OS decides by owner).
    /// `None` = unconfigured.
    pub auth_token: Option<String>,
    /// Memory log buffer budget per program (stdout+stderr shared), a size
    /// string such as `"2MB"` (kept verbatim for `config --get`/template
    /// echo; runtime bytes via [`DaemonSettings::log_buffer_bytes`]).
    pub log_buffer_size: String,
    pub app_dir: PathBuf,
    /// Persistent-state directory (harden-daemon-autostart): where the
    /// `unless-stopped` user-stop records live. MUST be absolute when
    /// configured and is deliberately independent of `log_dir` — changing or
    /// clearing the logs never touches the records. `None` = derived (see
    /// [`resolve_state_dir`]): `$STATE_DIRECTORY` (systemd injects the unit's
    /// `StateDirectory=`), then the platform State default.
    pub state_dir: Option<PathBuf>,
}

/// The `[daemon]` keys earlier control-plane designs removed. They are
/// accepted by the parser only so the error can name them and the fix,
/// instead of the generic "unknown field" (D7: a dead key that silently sits
/// in the file is worse than one that stops the daemon). The list was
/// `[host, port, auth_token]` before tcp-control-endpoint: `auth_token`
/// returned as a conditional key and left this list.
pub const REMOVED_DAEMON_KEYS: [&str; 3] = ["host", "port", "log_buffer_lines"];

fn removed_key_error(key: &str) -> String {
    if key == "log_buffer_lines" {
        return "daemon.log_buffer_lines has been removed: the in-memory log buffer is now a \
                per-program byte budget — set `log_buffer_size` instead (a size string, e.g. \
                `log_buffer_size = \"2MB\"`; `ak config --set log_buffer_size=2MB`), and delete \
                the old key"
            .to_string();
    }
    format!(
        "daemon.{key} has been removed: the control endpoint is one URL now — set `socket` \
         instead (a local IPC path or `tcp://host:port`; `ak config --set socket=<endpoint>`), \
         and delete this key with `ak config --delete {key}`"
    )
}

/// The endpoint-shape ↔ credential combination rule (tcp-control-endpoint
/// D2) — the one gate shared by every path that validates a whole config:
/// load-time (`load_or_default` → `validate`), `ak validate`, and the
/// `config` engine (`config_apply_sets` / `config_apply_deletes` /
/// `config_effective_value` all validate before answering). A `tcp://`
/// socket MUST carry a non-empty `auth_token` (the network can reach it and
/// the token is its only defense); a path-form socket MUST NOT (the OS
/// decides by owner; an application credential there is dead weight that
/// only pretends to add security). `Some(msg)` = invalid, with a message
/// that says how to fix it.
pub fn auth_pair_error(is_tcp: bool, auth_token: Option<&str>) -> Option<String> {
    let empty = auth_token.map(str::trim).unwrap_or("").is_empty();
    match (is_tcp, empty) {
        (true, true) => Some(
            "daemon.auth_token: a `tcp://` control endpoint is reachable from the network and \
             the token is its only defense — set a non-empty auth_token, or drop the tcp:// \
             form from `socket`"
                .to_string(),
        ),
        (false, false) => Some(
            "daemon.auth_token: only a `tcp://` socket takes a credential — a local IPC \
             endpoint has none (the OS decides by the endpoint owner); remove auth_token or \
             declare `socket = \"tcp://host:port\"`"
                .to_string(),
        ),
        _ => None,
    }
}

/// Shape of the `[daemon]` table as it appears on disk: every live key
/// optional (missing = built-in default) plus the removed ones, which exist
/// only to produce a targeted rejection.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DaemonSettingsRaw {
    log_level: Option<String>,
    log_dir: Option<PathBuf>,
    monitor_interval: Option<f64>,
    socket: Option<PathBuf>,
    auth_token: Option<String>,
    log_buffer_size: Option<String>,
    app_dir: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    host: Option<toml::Value>,
    port: Option<toml::Value>,
    /// Removed key: parsed only so the error can point at `log_buffer_size`.
    log_buffer_lines: Option<toml::Value>,
}

impl<'de> serde::Deserialize<'de> for DaemonSettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let raw = DaemonSettingsRaw::deserialize(d)?;
        for key in REMOVED_DAEMON_KEYS {
            let present = match key {
                "host" => raw.host.is_some(),
                "port" => raw.port.is_some(),
                "log_buffer_lines" => raw.log_buffer_lines.is_some(),
                _ => false,
            };
            if present {
                return Err(D::Error::custom(removed_key_error(key)));
            }
        }
        let mut out = DaemonSettings::default();
        if let Some(v) = raw.log_level {
            out.log_level = v;
        }
        if let Some(v) = raw.log_dir {
            out.log_dir = v;
        }
        if let Some(v) = raw.monitor_interval {
            out.monitor_interval = v;
        }
        if let Some(v) = raw.socket {
            out.socket = v;
        }
        out.auth_token = raw.auth_token.filter(|t| !t.is_empty());
        if let Some(v) = raw.log_buffer_size {
            out.log_buffer_size = v;
        }
        if let Some(v) = raw.app_dir {
            out.app_dir = v;
        }
        if let Some(v) = raw.state_dir {
            out.state_dir = Some(v);
        }
        Ok(out)
    }
}

impl Default for DaemonSettings {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
            log_dir: default_log_dir(),
            monitor_interval: 1.0,
            socket: crate::transport::Endpoint::default_path(),
            auth_token: None,
            log_buffer_size: DEFAULT_LOG_BUFFER_SIZE.to_string(),
            // Registry default name (run-daemon-first D9): `app.d` under the
            // daemon config's directory (production default
            // `/etc/appkeeper/app.d`). An explicit `app_dir` overrides it.
            app_dir: PathBuf::from("app.d"),
            state_dir: None,
        }
    }
}

impl DaemonSettings {
    /// The configured memory log-buffer budget in bytes (the global default
    /// for programs that do not override `log.buffer_size`). Falls back to
    /// the built-in 2MB if somehow unparsable (whole-config validation
    /// rejects invalid values before this is ever consulted at runtime).
    pub fn log_buffer_bytes(&self) -> u64 {
        parse_log_buffer_size(&self.log_buffer_size).unwrap_or(DEFAULT_LOG_BUFFER_BYTES)
    }
}

/// Everything the effective `state_dir` derivation needs, captured as plain
/// data so [`resolve_state_dir`] stays a pure, cross-platform-testable
/// function (Linux unit tests drive the Windows branches too).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateDirEnv {
    /// Explicit `daemon.state_dir` (load-time validated absolute).
    pub explicit: Option<PathBuf>,
    /// `STATE_DIRECTORY`: systemd injects the unit's `StateDirectory=`
    /// here — a colon-separated list, the first entry wins.
    pub state_directory: Option<String>,
    /// `$HOME` — anchors the unix non-root default.
    pub home: Option<String>,
    /// `$XDG_STATE_HOME`.
    pub xdg_state_home: Option<String>,
    /// `%ProgramData%` — the Windows service default anchor.
    pub program_data: Option<String>,
    /// `%LOCALAPPDATA%` — the Windows console default anchor.
    pub local_app_data: Option<String>,
    /// Effective uid (unix; root gets the `/var/lib` default).
    pub uid: u32,
    /// Windows service run mode (`daemon start --service`).
    pub service_mode: bool,
    /// Which platform's defaults to apply. Production passes `cfg!(windows)`;
    /// tests set either side.
    pub windows: bool,
}

impl StateDirEnv {
    /// Capture the real process context (actual env vars, actual uid and
    /// platform). `explicit` and `service_mode` come from the caller.
    pub fn capture(explicit: Option<&Path>, service_mode: bool) -> StateDirEnv {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        StateDirEnv {
            explicit: explicit.map(Path::to_path_buf),
            state_directory: var("STATE_DIRECTORY"),
            home: var("HOME"),
            xdg_state_home: var("XDG_STATE_HOME"),
            program_data: var("ProgramData"),
            local_app_data: var("LOCALAPPDATA"),
            uid: current_uid(),
            service_mode,
            windows: cfg!(windows),
        }
    }
}

/// Effective uid on unix; a placeholder on Windows (uid is unused there).
fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// The effective uid of the current process (unix; `0` placeholder on
/// Windows). Safe wrapper over the platform getter, shared by the state-dir
/// resolution and the `ak dev` elevation gate.
pub fn effective_uid() -> u32 {
    current_uid()
}

/// The effective persistent-state directory (configuration spec):
/// explicit `state_dir` → `$STATE_DIRECTORY` → platform State default.
///
/// Platform defaults: unix root `/var/lib/appkeeper/<uid>`; unix non-root
/// `$XDG_STATE_HOME/appkeeper` (else `~/.local/state/appkeeper`); Windows
/// service `%ProgramData%\appkeeper\state`, console `%LOCALAPPDATA%\appkeeper\
/// state`. Returns `None` when nothing is derivable (e.g. unix non-root
/// without HOME) — the caller falls back to `log_dir` with a warning instead
/// of refusing to start.
pub fn resolve_state_dir(env: &StateDirEnv) -> Option<PathBuf> {
    // 1. Explicit configuration wins over everything (spec: 显式配置优先 —
    // even a present STATE_DIRECTORY is ignored).
    if let Some(p) = &env.explicit
        && !p.as_os_str().is_empty()
    {
        return Some(p.clone());
    }
    // 2. systemd StateDirectory injection: `/var/lib/appkeeper/<uid>` for the
    // unit rendered by `daemon install`. Empty entries are skipped.
    if let Some(list) = env.state_directory.as_deref()
        && let Some(first) = list.split(':').map(str::trim).find(|s| !s.is_empty())
    {
        return Some(PathBuf::from(first));
    }
    // 3. Platform State default.
    if env.windows {
        let base = if env.service_mode {
            env.program_data.as_deref()
        } else {
            env.local_app_data.as_deref()
        };
        return base.map(|b| PathBuf::from(b).join("appkeeper").join("state"));
    }
    if env.uid == 0 {
        return Some(PathBuf::from("/var/lib/appkeeper").join(env.uid.to_string()));
    }
    let base = match env.xdg_state_home.as_deref().map(str::trim) {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => {
            let home = PathBuf::from(env.home.as_deref()?);
            home.join(".local").join("state")
        }
    };
    Some(base.join("appkeeper"))
}

/// Everything the default daemon-config-path resolution needs
/// (harden-daemon-autostart 5.1), captured as plain data so
/// [`resolve_default_config_path`] stays a pure, cross-platform-testable
/// function (Linux unit tests drive the Windows branches too).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigPathEnv {
    /// Which platform's defaults to apply. Production passes `cfg!(windows)`;
    /// tests set either side.
    pub windows: bool,
    /// `%ProgramData%` — anchors the machine-level default.
    pub program_data: Option<String>,
    /// `%APPDATA%` — anchors the legacy (pre-5.1) per-user default.
    pub appdata: Option<String>,
    /// `%USERPROFILE%` — the last-ditch anchor when both env vars above are
    /// missing (the pre-5.1 code's corner; mirrors its fallback shape).
    pub user_profile: Option<String>,
    /// `%ProgramData%\appkeeper\daemon.toml` exists (the caller probes the
    /// real filesystem; the pure check must not do IO).
    pub program_data_exists: bool,
    /// `%APPDATA%\appkeeper\daemon.toml` exists.
    pub appdata_exists: bool,
}

impl ConfigPathEnv {
    /// Capture the real process context (actual env vars and the existence
    /// of the two candidate paths). Existence is only probed on Windows —
    /// the Windows paths are meaningless elsewhere.
    pub fn capture() -> ConfigPathEnv {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let windows = cfg!(windows);
        let probe = |anchor: &Option<String>| -> bool {
            windows
                && anchor
                    .as_deref()
                    .map(|a| Path::new(a).join("appkeeper").join("daemon.toml").exists())
                    .unwrap_or(false)
        };
        ConfigPathEnv {
            windows,
            program_data: var("ProgramData"),
            appdata: var("APPDATA"),
            user_profile: var("USERPROFILE"),
            program_data_exists: probe(&var("ProgramData")),
            appdata_exists: probe(&var("APPDATA")),
        }
    }
}

/// The platform default daemon config path (configuration spec): Linux
/// `/etc/appkeeper/daemon.toml`; Windows `%ProgramData%\appkeeper\daemon.toml`
/// (machine-level, so the service account can read it).
///
/// harden-daemon-autostart 5.1 legacy fallback: when the machine-level file
/// does not exist and the old `%APPDATA%\appkeeper\daemon.toml` does, the
/// old path wins so an upgraded install keeps reading its config. When
/// neither exists the machine-level path wins (fresh installs land there;
/// the first write creates it). `%ProgramData%` unset entirely leaves only
/// the legacy anchors (`%APPDATA%`, then `%USERPROFILE%` — the pre-5.1
/// corner shape).
pub fn resolve_default_config_path(env: &ConfigPathEnv) -> PathBuf {
    if !env.windows {
        return PathBuf::from("/etc/appkeeper/daemon.toml");
    }
    let new_path = env
        .program_data
        .as_deref()
        .map(|pd| Path::new(pd).join("appkeeper").join("daemon.toml"));
    if env.program_data_exists
        && let Some(p) = new_path
    {
        return p;
    }
    let legacy_path = env
        .appdata
        .as_deref()
        .map(|ad| Path::new(ad).join("appkeeper").join("daemon.toml"))
        .or_else(|| {
            env.user_profile.as_deref().map(|up| {
                Path::new(up)
                    .join("AppData")
                    .join("Roaming")
                    .join("appkeeper")
                    .join("daemon.toml")
            })
        });
    // Legacy fallback: the machine-level file is missing (or its env anchor
    // is gone) and the old one exists (spec: 旧 Windows 配置路径兼容回退).
    if !env.program_data_exists
        && env.appdata_exists
        && let Some(legacy) = legacy_path
    {
        return legacy;
    }
    // Neither file exists (or neither anchor is usable): the machine-level
    // path is the default going forward — unless %ProgramData% is missing
    // entirely, in which case the legacy anchor is the only usable one.
    new_path
        .or(legacy_path)
        .unwrap_or_else(|| PathBuf::from("daemon.toml"))
}

/// harden-daemon-autostart 5.3: `Some(target)` when `config_path` IS the
/// legacy `%APPDATA%` default path (the fallback hit) — the machine-level
/// path the `daemon install` migration hint tells the user to move it to.
/// `None` on non-Windows, for any other path, or when the machine-level
/// anchor is not derivable (no `%ProgramData%`).
pub fn legacy_config_migration_target(env: &ConfigPathEnv, config_path: &Path) -> Option<PathBuf> {
    if !env.windows {
        return None;
    }
    let legacy = Path::new(env.appdata.as_deref()?)
        .join("appkeeper")
        .join("daemon.toml");
    // Windows paths compare case-insensitively; the string forms are enough
    // here (both sides come from the same env-derived spelling).
    if !config_path
        .to_string_lossy()
        .eq_ignore_ascii_case(&legacy.to_string_lossy())
    {
        return None;
    }
    env.program_data
        .as_deref()
        .map(|pd| Path::new(pd).join("appkeeper").join("daemon.toml"))
}

impl DaemonConfig {
    /// Load the daemon config; a missing file means "run with defaults".
    pub fn load_or_default(path: &Path) -> Result<(DaemonConfig, bool)> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let cfg: DaemonConfig = toml::from_str(&text).with_context(|| {
                    format!("failed to parse daemon config: {}", path.display())
                })?;
                cfg.validate()?;
                Ok((cfg, true))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok((DaemonConfig::empty(), false))
            }
            Err(e) => Err(e).with_context(|| format!("failed to read {}", path.display())),
        }
    }

    pub fn empty() -> Self {
        DaemonConfig {
            daemon: DaemonSettings::default(),
            app_default: None,
            webui: None,
        }
    }

    /// The webui console intent this config expresses: `None` when the
    /// `[webui]` section is absent (console off, presence-based).
    pub fn webui_listen(&self) -> Option<&str> {
        self.webui.as_ref().map(|w| w.listen.as_str())
    }

    /// The console's token mode; `None` when the `[webui]` section is absent
    /// (the section's presence is the on/off switch, so absence means "no
    /// console" rather than "auto"). Token generation is a daemon concern —
    /// this only reports the configured intent (design D9).
    pub fn webui_token_mode(&self) -> Option<WebuiTokenMode> {
        self.webui.as_ref().map(|w| w.token_mode())
    }

    /// The control-plane IPC endpoint this config resolves to. Built-in
    /// defaults land on [`crate::transport::Endpoint::default_endpoint`].
    pub fn control_endpoint(&self) -> Result<crate::transport::Endpoint, String> {
        crate::transport::Endpoint::parse(&self.daemon.socket.to_string_lossy())
            .map_err(|e| e.to_string())
    }

    pub fn validate(&self) -> Result<()> {
        let mut errors = Vec::new();
        let d = &self.daemon;
        if !matches!(
            d.log_level.as_str(),
            "trace" | "debug" | "info" | "warn" | "error"
        ) {
            errors.push(format!("daemon.log_level: unknown level {:?}", d.log_level));
        }
        if d.log_dir.as_os_str().is_empty() {
            errors.push("daemon.log_dir: must not be empty".to_string());
        } else if !d.log_dir.is_absolute() {
            errors.push(format!(
                "daemon.log_dir: {:?} must be an absolute path (e.g. log_dir = \"/var/log/appkeeper\")",
                d.log_dir
            ));
        }
        // state_dir holds the persistent user-stop records: a relative value
        // would drift with the working directory, so it is rejected like
        // log_dir (harden-daemon-autostart, configuration spec).
        if let Some(sd) = &d.state_dir {
            if sd.as_os_str().is_empty() {
                errors.push("daemon.state_dir: must not be empty".to_string());
            } else if !sd.is_absolute() {
                errors.push(format!(
                    "daemon.state_dir: {:?} must be an absolute path (e.g. state_dir = \"/var/lib/appkeeper/state\")",
                    sd
                ));
            }
        }
        if d.monitor_interval <= 0.0 || d.monitor_interval > 60.0 {
            errors.push(format!(
                "daemon.monitor_interval: {} out of range (0, 60]",
                d.monitor_interval
            ));
        }
        match self.control_endpoint() {
            Err(e) => errors.push(format!("daemon.socket: {e}")),
            Ok(ep) => {
                if let Some(msg) = auth_pair_error(ep.is_tcp(), d.auth_token.as_deref()) {
                    errors.push(msg);
                }
            }
        }
        if let Err(e) = parse_log_buffer_size(&d.log_buffer_size) {
            errors.push(format!("daemon.log_buffer_size: {e:#}"));
        }
        if let Some(def) = &self.app_default {
            check_level_defaults("[app-default]", def, &mut errors);
        }
        if let Some(w) = &self.webui {
            if let Err(e) = validate_listen_addr(&w.listen) {
                errors.push(format!("webui.listen: {e}"));
            }
            // `auto` (the default) needs no further check; any other non-empty
            // value is a fixed token. An empty value is the only rejected
            // form: there is no unauthenticated console to fall back to.
            if w.auth_token.as_deref() == Some("") {
                errors.push("webui.auth_token: must be `auto` or a non-empty string".to_string());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            bail!(
                "daemon config validation failed:\n  - {}",
                errors.join("\n  - ")
            );
        }
    }
}

/// The `[app-default]` layer an explicit `-c/--config` contributes to
/// foreground (`ak dev`) runs.
///
/// `ak dev` MUST NOT require a daemon config: without `-c` this returns
/// `Ok(None)` and the built-in defaults apply. With `-c`, only the
/// `[app-default]` table is used; the daemon-only keys (`log_dir`, `socket`,
/// `webui`, …) are parsed but deliberately NOT validated — a relative
/// `log_dir` or a `tcp://` socket without `auth_token` is irrelevant to a
/// foreground run and must not turn into a refusal. The `[app-default]` table
/// itself keeps the same field checks as everywhere else.
pub fn load_foreground_defaults(config_path: Option<&Path>) -> Result<Option<AppDefaults>> {
    let Some(path) = config_path else {
        return Ok(None);
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    let cfg: DaemonConfig = toml::from_str(&text)
        .with_context(|| format!("failed to parse daemon config: {}", path.display()))?;
    if let Some(def) = &cfg.app_default {
        let mut errors = Vec::new();
        check_level_defaults("[app-default]", def, &mut errors);
        if !errors.is_empty() {
            bail!("[app-default]: {}", errors.join("; "));
        }
    }
    Ok(cfg.app_default)
}

// ---------------------------------------------------------------------------
// app-level default fields (used by daemon [app-default] and app [app])
// ---------------------------------------------------------------------------

/// The `log` sub-table: rotation policy. Both fields are optional and merge
/// field-wise across layers (program > app > app-default > built-in), so a
/// program that only sets `max_size` keeps the app-level `keep`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LogOptions {
    /// Size string (`"10MB"`, `"1GB"`, bytes). `"0"` disables rotation.
    pub max_size: Option<String>,
    /// Number of compressed archives to keep (`log-management` spec).
    pub keep: Option<u32>,
    /// In-memory log buffer byte budget for this program (`"2MB"`; must be
    /// > 0). Merged field-wise across `[program.*] > [app] > [app-default]`;
    /// the daemon-level `log_buffer_size` sits below those layers.
    pub buffer_size: Option<String>,
    /// Write log files at all (`true` → disk + rotation, `false` → memory
    /// ring and terminal only). Unset falls back to the host default
    /// (daemon `true`, `ak dev` `false`). Accepted alongside rotation keys
    /// even when `false`; non-boolean values are rejected by deserialization.
    pub file: Option<bool>,
}

/// Optional program-level knobs shared across layers. Each layer may set any
/// subset; resolution picks the highest layer that sets a field.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LevelOptions {
    pub restart: Option<RestartPolicy>,
    /// Deprecated alias (read-only): boolean "pull up at daemon start".
    pub autostart: Option<bool>,
    pub priority: Option<i32>,
    /// Deprecated alias (read-only): the old restart policy field.
    pub autorestart: Option<RestartPolicy>,
    pub exit_codes: Option<Vec<i32>>,
    pub restart_backoff: Option<f64>,
    pub max_restart_backoff: Option<f64>,
    pub max_restarts: Option<u32>,
    pub backoff_reset_after: Option<f64>,
    pub startsecs: Option<f64>,
    pub startretries: Option<u32>,
    pub stop_timeout: Option<f64>,
    pub restart_on_unhealthy: Option<bool>,
    pub log: Option<LogOptions>,
    /// Removed flat key: accepted by the parser only so the error can name the
    /// `log = { ... }` rewrite (configuration spec: 旧日志键被拒绝).
    pub log_max_size: Option<toml::Value>,
    /// Removed flat key (see `log_max_size`).
    pub log_rotate_keep: Option<toml::Value>,
    /// Program-only in the first phase: parsed on the default layers only so
    /// the error can name the `[program.*]`-only rule.
    pub sandbox: Option<toml::Value>,
}

/// Defaults shared by every app, from the daemon config `[app-default]` table.
pub type AppDefaults = LevelOptions;

/// One `[program.<name>.action.<action-name>]` table as written on disk.
/// Only `command` is required; `timeout` is optional (seconds, default
/// [`DEFAULT_ACTION_TIMEOUT`], must be > 0).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRaw {
    pub command: String,
    #[serde(default)]
    pub timeout: Option<u64>,
}

/// The `[app]` table of an app config: metadata plus app-level defaults.
/// This is where `ak compose` micro-tuning flags are written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppMeta {
    /// Removed key (unify-name-desc D1): the app name IS the registration
    /// record's file stem, so `id` no longer exists. Parsed only so the error
    /// can name the rewrite (`name = "<record stem>"` or delete the key).
    pub id: Option<toml::Value>,
    /// App name when declared: MUST pass the identifier charset and equal the
    /// registration record's file stem. This is the identity, not a label.
    pub name: Option<String>,
    /// Human-facing description (may span lines). Display only; never used
    /// for addressing or uniqueness. Shared bounds with `[program.*] desc`.
    pub desc: Option<String>,
    /// Removed key: parsed only so the error can name the `desc` rewrite.
    pub description: Option<toml::Value>,
    pub restart: Option<RestartPolicy>,
    /// Deprecated alias (read-only).
    pub autostart: Option<bool>,
    pub priority: Option<i32>,
    /// Deprecated alias (read-only).
    pub autorestart: Option<RestartPolicy>,
    pub exit_codes: Option<Vec<i32>>,
    pub restart_backoff: Option<f64>,
    pub max_restart_backoff: Option<f64>,
    pub max_restarts: Option<u32>,
    pub backoff_reset_after: Option<f64>,
    pub startsecs: Option<f64>,
    pub startretries: Option<u32>,
    pub stop_timeout: Option<f64>,
    pub restart_on_unhealthy: Option<bool>,
    pub log: Option<LogOptions>,
    /// Removed flat keys (see [`LevelOptions`]).
    pub log_max_size: Option<toml::Value>,
    pub log_rotate_keep: Option<toml::Value>,
    /// Program-only in the first phase (see [`LevelOptions::sandbox`]).
    pub sandbox: Option<toml::Value>,
}

/// Hard-break the two removed flat log keys with an actionable rewrite
/// (add-log-governance D1). `None` when neither key is present.
fn legacy_log_keys_error(
    label: &str,
    max_size: Option<&toml::Value>,
    keep: Option<&toml::Value>,
) -> Option<String> {
    if max_size.is_none() && keep.is_none() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(v) = max_size {
        parts.push(format!("max_size = {v}"));
    }
    if let Some(v) = keep {
        parts.push(format!("keep = {v}"));
    }
    Some(format!(
        "{label}: `log_max_size` / `log_rotate_keep` were removed — write the `log` table instead: \
         log = {{ {} }}",
        parts.join(", ")
    ))
}

fn check_level_defaults(label: &str, l: &AppDefaults, errors: &mut Vec<String>) {
    if let Some(msg) =
        legacy_log_keys_error(label, l.log_max_size.as_ref(), l.log_rotate_keep.as_ref())
    {
        errors.push(msg);
    }
    if l.sandbox.is_some() {
        errors.push(format!(
            "{label}: `sandbox` is only supported on [program.*]; the default layers do not \
             merge it"
        ));
    }
    if let Some(bs) = l.log.as_ref().and_then(|l| l.buffer_size.as_deref())
        && let Err(e) = parse_log_buffer_size(bs)
    {
        errors.push(format!("{label}.log.buffer_size: {e:#}"));
    }
    if let Some(b) = l.restart_backoff
        && b <= 0.0
    {
        errors.push(format!("{label}.restart_backoff must be > 0"));
    }
    if let (Some(mx), Some(mn)) = (l.max_restart_backoff, l.restart_backoff)
        && mx < mn
    {
        errors.push(format!(
            "{label}.max_restart_backoff must be >= restart_backoff"
        ));
    }
    if let Some(t) = l.stop_timeout
        && t < 0.0
    {
        errors.push(format!("{label}.stop_timeout must be >= 0"));
    }
    if let Some(s) = l.startsecs
        && s < 0.0
    {
        errors.push(format!("{label}.startsecs must be >= 0"));
    }
    if let Some(b) = l.backoff_reset_after
        && b < 0.0
    {
        errors.push(format!("{label}.backoff_reset_after must be >= 0"));
    }
}

// ---------------------------------------------------------------------------
// app config file
// ---------------------------------------------------------------------------

/// Filesystem permission of one `sandbox.file` rule. `r` allows reading,
/// listing and executing; `rw` adds creating, modifying, deleting, renaming
/// and truncating. Ordered so the wider right wins when duplicates merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FileRuleAccess {
    #[serde(rename = "r")]
    Read,
    #[serde(rename = "rw")]
    ReadWrite,
}

/// One resolved `sandbox.file` rule: a canonical directory and its access.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileRule {
    pub path: PathBuf,
    pub access: FileRuleAccess,
}

/// One `sandbox` table as written on disk. Every field is optional; an absent
/// table and `{}` stay distinguishable at the [`ProgramRaw`] layer.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxRaw {
    /// CPU cores; integer or float (validated when the program is resolved).
    pub cpu: Option<toml::Value>,
    /// Memory limit: a byte integer or a size string such as `"512MB"`.
    pub mem: Option<toml::Value>,
    /// `<absolute directory>:r|rw` entries. `Some([])` denies everything.
    pub file: Option<Vec<String>>,
}

/// The validated sandbox of one program; a `None` field applies no limit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SandboxSpec {
    /// CPU cores (finite, > 0).
    pub cpu: Option<f64>,
    /// Memory limit in bytes (> 0).
    pub mem: Option<u64>,
    /// `None` = file access unrestricted; `Some([])` = deny all file access.
    pub file: Option<Vec<FileRule>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppRaw {
    #[serde(default)]
    pub app: Option<AppMeta>,
    #[serde(default)]
    pub program: BTreeMap<String, ProgramRaw>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProgramRaw {
    /// Custom actions declared as `[program.<name>.action.<action-name>]`
    /// tables; the map key is the action name (configuration spec: 动作定义表).
    pub action: BTreeMap<String, ActionRaw>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    /// Program-level description (`[program.<name>] desc`). Display only and
    /// never part of the definition hash (unify-name-desc D2); when absent
    /// the program's description falls back to the owning app's `desc`.
    pub desc: Option<String>,
    pub work_dir: Option<PathBuf>,
    pub env: Option<BTreeMap<String, String>>,
    /// Unix run identity: a user name or a numeric uid. Absent = inherit the
    /// daemon's effective user (resolved from `getpwuid(geteuid())`, never
    /// from `$USER`). Rejected on Windows.
    pub user: Option<String>,
    /// Unix primary group: a group name or a numeric gid. Absent = the target
    /// user's passwd primary group (or the daemon's egid when `user` is also
    /// absent). Rejected on Windows.
    pub group: Option<String>,
    /// Unix file-creation mask as a quoted octal string (`"0027"`). Absent =
    /// inherit the daemon's umask. Rejected on Windows.
    pub umask: Option<String>,
    pub depends_on: Option<Vec<String>>,
    pub restart: Option<RestartPolicy>,
    /// Deprecated alias (read-only).
    pub autorestart: Option<RestartPolicy>,
    pub exit_codes: Option<Vec<i32>>,
    pub restart_backoff: Option<f64>,
    pub max_restart_backoff: Option<f64>,
    pub max_restarts: Option<u32>,
    pub backoff_reset_after: Option<f64>,
    pub startsecs: Option<f64>,
    pub startretries: Option<u32>,
    pub stop_timeout: Option<f64>,
    pub restart_on_unhealthy: Option<bool>,
    pub log: Option<LogOptions>,
    /// Removed flat keys (see [`LevelOptions`]).
    pub log_max_size: Option<toml::Value>,
    pub log_rotate_keep: Option<toml::Value>,
    pub health_check: Option<String>,
    pub health_interval: Option<f64>,
    pub health_timeout: Option<f64>,
    pub health_retries: Option<u32>,
    pub health_start_period: Option<f64>,
    /// Optional resource/file sandbox (Linux only; program layer only).
    pub sandbox: Option<SandboxRaw>,
}

impl AppRaw {
    pub fn load(path: &Path) -> Result<(AppRaw, PathBuf)> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read app config: {}", path.display()))?;
        let raw: AppRaw = toml::from_str(&text)
            .with_context(|| format!("failed to parse app config: {}", path.display()))?;
        if raw.program.is_empty() {
            bail!("app config {} has no [program.*] tables", path.display());
        }
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        Ok((raw, dir))
    }
}

// ---------------------------------------------------------------------------
// resolved model
// ---------------------------------------------------------------------------

/// One resolved custom action: the command template (substituted at spawn
/// time) and the effective timeout in seconds.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedAction {
    pub command: String,
    pub timeout: u64,
}

/// One resolved Unix user identity (process-management spec: 子进程运行身份).
/// Resolution happens at config-load time so unknown accounts fail `ak
/// validate` / compose previews early; the pre-fetched group list keeps the
/// post-fork `pre_exec` closure free of non-async-signal-safe lookups.
#[derive(Debug, Clone, Serialize)]
pub struct UserSpec {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    /// Supplementary groups, including the passwd primary gid.
    pub groups: Vec<u32>,
    pub home: PathBuf,
    pub shell: PathBuf,
}

/// One resolved Unix primary group override.
#[derive(Debug, Clone, Serialize)]
pub struct GroupSpec {
    pub name: String,
    pub gid: u32,
}

/// Parse a quoted octal `umask` (`"0027"`, `"0o27"`). Values above `0o777`
/// and non-octal spellings are rejected (configuration spec).
fn parse_umask(s: &str) -> Result<u32> {
    let raw = s.trim();
    let digits = raw
        .strip_prefix("0o")
        .or_else(|| raw.strip_prefix("0O"))
        .unwrap_or(raw);
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        bail!("umask {s:?} must be an octal string such as \"0027\" (0..=0777)");
    }
    let value = u32::from_str_radix(digits, 8)
        .with_context(|| format!("umask {s:?} is not a valid octal value"))?;
    if value > 0o777 {
        bail!("umask {s:?} must be <= \"0777\"");
    }
    Ok(value)
}

#[cfg(unix)]
mod identity {
    use std::ffi::{CStr, CString};

    use anyhow::{Context, Result, bail};

    use super::{GroupSpec, UserSpec};

    struct Passwd {
        name: String,
        uid: u32,
        gid: u32,
        home: String,
        shell: String,
    }

    fn c_string(s: &str) -> Result<CString> {
        CString::new(s).map_err(|_| anyhow::anyhow!("identity contains a NUL byte: {s:?}"))
    }

    /// `getpwnam_r` with a growing buffer; the raw pointers are copied into
    /// an owned struct before the buffer drops.
    fn passwd_by_name(name: &CStr) -> Option<Passwd> {
        let mut buf = vec![0i8; 1024];
        loop {
            // SAFETY: `pw` is zero-initialized storage; the call fills it and
            // points `result` into `buf`, which outlives the copy below.
            let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = unsafe {
                libc::getpwnam_r(
                    name.as_ptr(),
                    &mut pw,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return None;
                }
                // SAFETY: on success the fields point into `buf`.
                let copy = unsafe {
                    Passwd {
                        name: CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned(),
                        uid: pw.pw_uid,
                        gid: pw.pw_gid,
                        home: CStr::from_ptr(pw.pw_dir).to_string_lossy().into_owned(),
                        shell: CStr::from_ptr(pw.pw_shell).to_string_lossy().into_owned(),
                    }
                };
                return Some(copy);
            }
            if rc == libc::ERANGE && buf.len() < (1 << 20) {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            return None;
        }
    }

    fn passwd_by_uid(uid: u32) -> Option<Passwd> {
        let mut buf = vec![0i8; 1024];
        loop {
            // SAFETY: same pattern as `passwd_by_name`.
            let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc =
                unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut result) };
            if rc == 0 {
                if result.is_null() {
                    return None;
                }
                // SAFETY: on success the fields point into `buf`.
                let copy = unsafe {
                    Passwd {
                        name: CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned(),
                        uid: pw.pw_uid,
                        gid: pw.pw_gid,
                        home: CStr::from_ptr(pw.pw_dir).to_string_lossy().into_owned(),
                        shell: CStr::from_ptr(pw.pw_shell).to_string_lossy().into_owned(),
                    }
                };
                return Some(copy);
            }
            if rc == libc::ERANGE && buf.len() < (1 << 20) {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            return None;
        }
    }

    fn group_by_name(name: &CStr) -> Option<(String, u32)> {
        let mut buf = vec![0i8; 1024];
        loop {
            // SAFETY: `gr` is zero-initialized storage; the call fills it and
            // points `result` into `buf`.
            let mut gr: libc::group = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::group = std::ptr::null_mut();
            let rc = unsafe {
                libc::getgrnam_r(
                    name.as_ptr(),
                    &mut gr,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return None;
                }
                // SAFETY: on success the name points into `buf`.
                let copy = unsafe {
                    (
                        CStr::from_ptr(gr.gr_name).to_string_lossy().into_owned(),
                        gr.gr_gid,
                    )
                };
                return Some(copy);
            }
            if rc == libc::ERANGE && buf.len() < (1 << 20) {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            return None;
        }
    }

    fn group_by_gid(gid: u32) -> Option<(String, u32)> {
        let mut buf = vec![0i8; 1024];
        loop {
            // SAFETY: same pattern as `group_by_name`.
            let mut gr: libc::group = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::group = std::ptr::null_mut();
            let rc =
                unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut result) };
            if rc == 0 {
                if result.is_null() {
                    return None;
                }
                // SAFETY: on success the name points into `buf`.
                let copy = unsafe {
                    (
                        CStr::from_ptr(gr.gr_name).to_string_lossy().into_owned(),
                        gr.gr_gid,
                    )
                };
                return Some(copy);
            }
            if rc == libc::ERANGE && buf.len() < (1 << 20) {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            return None;
        }
    }

    /// `getgrouplist` with the POSIX grow-and-retry dance. Always contains
    /// the primary `gid`; on failure it degrades to just that gid.
    fn supplementary_groups(name: &CStr, gid: u32) -> Vec<u32> {
        let mut n: libc::c_int = 16;
        loop {
            let mut groups = vec![0 as libc::gid_t; n as usize];
            let rc = unsafe {
                libc::getgrouplist(
                    name.as_ptr(),
                    gid as libc::gid_t,
                    groups.as_mut_ptr(),
                    &mut n,
                )
            };
            if rc >= 0 {
                groups.truncate(n as usize);
                let mut out: Vec<u32> = groups.into_iter().collect();
                if !out.contains(&gid) {
                    out.push(gid);
                }
                return out;
            }
            if n <= 0 || n as usize > (1 << 20) {
                return vec![gid];
            }
        }
    }

    pub(super) fn resolve_user(value: &str) -> Result<UserSpec> {
        let name = value.trim();
        if name.is_empty() {
            bail!("user must not be empty");
        }
        let cname = c_string(name)?;
        let entry =
            passwd_by_name(&cname).or_else(|| name.parse::<u32>().ok().and_then(passwd_by_uid));
        let entry = entry.with_context(|| format!("user {name:?} does not exist"))?;
        let groups = supplementary_groups(&cname, entry.gid);
        let shell = if entry.shell.is_empty() {
            "/bin/sh".to_string()
        } else {
            entry.shell
        };
        Ok(UserSpec {
            name: entry.name,
            uid: entry.uid,
            gid: entry.gid,
            groups,
            home: entry.home.into(),
            shell: shell.into(),
        })
    }

    pub(super) fn resolve_group(value: &str) -> Result<GroupSpec> {
        let name = value.trim();
        if name.is_empty() {
            bail!("group must not be empty");
        }
        let cname = c_string(name)?;
        let entry =
            group_by_name(&cname).or_else(|| name.parse::<u32>().ok().and_then(group_by_gid));
        let (name, gid) = entry.with_context(|| format!("group {name:?} does not exist"))?;
        Ok(GroupSpec { name, gid })
    }
}

/// Resolve the three Unix identity knobs. On non-Unix platforms any of them
/// is a hard validation error (configuration spec: 仅 Unix).
fn resolve_identity(
    prog_name: &str,
    raw: &ProgramRaw,
) -> Result<(Option<UserSpec>, Option<GroupSpec>, Option<u32>)> {
    let umask = raw
        .umask
        .as_deref()
        .map(parse_umask)
        .transpose()
        .with_context(|| format!("program[{prog_name}]: invalid umask"))?;
    #[cfg(unix)]
    {
        let user = raw
            .user
            .as_deref()
            .map(identity::resolve_user)
            .transpose()
            .with_context(|| format!("program[{prog_name}]: invalid user"))?;
        let group = raw
            .group
            .as_deref()
            .map(identity::resolve_group)
            .transpose()
            .with_context(|| format!("program[{prog_name}]: invalid group"))?;
        Ok((user, group, umask))
    }
    #[cfg(not(unix))]
    {
        if raw.user.is_some() || raw.group.is_some() || raw.umask.is_some() {
            bail!("program[{prog_name}]: `user`, `group` and `umask` are only supported on unix");
        }
        Ok((None, None, None))
    }
}

/// Resolve one Unix account by name or numeric uid outside the config layer:
/// the `ak webui` handoff needs passwd identity variables (home, shell) for
/// the caller it launches the browser as.
#[cfg(unix)]
pub fn resolve_user_identity(value: &str) -> Result<UserSpec> {
    identity::resolve_user(value)
}

/// Daemon-side feasibility gate for the identity knobs (process-management
/// spec: 执行前拦截). Deliberately separate from [`resolve_app`]: `ak validate`
/// runs as the *caller*, so comparing its euid with the target uid would
/// reject perfectly good configs for a root daemon.
///
/// Returns non-fatal warnings (currently "runs as root") on success and the
/// rejection reason when the daemon could never switch to the requested
/// identity. Must be called before anything is written or started.
#[cfg(unix)]
pub fn check_identity_feasible(app: &ResolvedApp) -> Result<Vec<String>> {
    // SAFETY: plain getters.
    let (euid, egid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let mut warnings = Vec::new();
    for p in &app.programs {
        let run_uid = p.user.as_ref().map(|u| u.uid).unwrap_or(euid);
        let effective_gid = p
            .group
            .as_ref()
            .map(|g| g.gid)
            .or_else(|| p.user.as_ref().map(|u| u.gid))
            .unwrap_or(egid);
        if run_uid == 0 {
            warnings.push(format!(
                "program[{}]: runs as root (uid 0) — set `user` to run it as an unprivileged account",
                p.name
            ));
        }
        if euid == 0 {
            // Root can install any uid/gid/groups triple.
            continue;
        }
        if run_uid != euid {
            bail!(
                "program[{}]: `user` resolves to uid {run_uid}, but appkeeper runs as uid {euid} — \
                 a non-root daemon cannot switch users; start the daemon as root or omit `user`",
                p.name
            );
        }
        // Same user: only a group switch remains, and `setgid` may only reach
        // a group the daemon is already a member of.
        if effective_gid != egid && !process_groups().contains(&(effective_gid as libc::gid_t)) {
            bail!(
                "program[{}]: `group` resolves to gid {effective_gid}, which is not one of the \
                 daemon's groups — a non-root daemon cannot switch to it; start the daemon as \
                 root or use a group the daemon belongs to",
                p.name
            );
        }
    }
    Ok(warnings)
}

#[cfg(not(unix))]
pub fn check_identity_feasible(_app: &ResolvedApp) -> Result<Vec<String>> {
    // `user`/`group`/`umask` are rejected during parsing on this platform.
    Ok(Vec::new())
}

/// The daemon's supplementary groups, used to decide whether a non-root
/// `setgid` can succeed.
#[cfg(unix)]
fn process_groups() -> Vec<libc::gid_t> {
    // SAFETY: `getgroups(0, NULL)` only reports the count; the second call
    // fills a buffer of exactly that size.
    unsafe {
        let count = libc::getgroups(0, std::ptr::null_mut());
        if count <= 0 {
            return Vec::new();
        }
        let mut groups = vec![0 as libc::gid_t; count as usize];
        let written = libc::getgroups(count, groups.as_mut_ptr());
        if written < 0 {
            return Vec::new();
        }
        groups.truncate(written as usize);
        groups
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthCheck {
    pub kind: HealthKind,
    pub interval: f64,
    pub timeout: f64,
    pub retries: u32,
    pub start_period: f64,
}

#[derive(Debug, Clone, Serialize)]
pub enum HealthKind {
    Http { url: String },
    Tcp { addr: String },
    Exec { command: String, args: Vec<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedProgram {
    /// Owning app name; `None` for a **standalone program** (an
    /// `app_dir/adhoc/<name>.toml` record produced by `ak run` or by an older
    /// run version, add-standalone-programs D2). Standalone programs are not
    /// app members: they have no app identity and are addressed by their
    /// globally unique program name.
    ///
    /// Skipped by serde so [`def_hash`] stays ownership-independent: adopting
    /// a record as standalone (or re-owning it) changes no process behavior
    /// and must not surface as a pending definition change.
    #[serde(skip)]
    pub app: Option<String>,
    pub name: String,
    /// Program-level `desc` (`[program.<name>] desc`; for an older standalone
    /// record also the folded `[app] desc`). Display only: skipped by serde so
    /// [`def_hash`] stays metadata-independent — a desc-only edit must not
    /// surface as a pending definition change (unify-name-desc D2/D4).
    #[serde(skip)]
    pub desc: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    /// Custom actions of this program, validated at resolve time
    /// (actions spec: 自定义动作执行契约).
    pub actions: BTreeMap<String, ResolvedAction>,
    pub work_dir: PathBuf,
    pub env: BTreeMap<String, String>,
    /// Resolved run identity (Unix). `None` = inherit the daemon's effective
    /// user; `group` overrides the primary group independently.
    pub user: Option<UserSpec>,
    pub group: Option<GroupSpec>,
    /// File-creation mask applied to the child before exec (Unix).
    pub umask: Option<u32>,
    pub depends_on: Vec<String>,
    pub restart: RestartPolicy,
    pub exit_codes: Vec<i32>,
    pub restart_backoff: f64,
    pub max_restart_backoff: f64,
    pub max_restarts: u32,
    pub backoff_reset_after: f64,
    pub startsecs: f64,
    pub startretries: u32,
    pub stop_timeout: f64,
    pub restart_on_unhealthy: bool,
    pub log_max_size: Option<u64>,
    pub log_rotate_keep: u32,
    /// Declared `log.file` (field-wise merged across program > app >
    /// app-default). `None` = the host default applies (daemon true, dev
    /// false); the effective value is fixed at program construction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<bool>,
    /// Declared per-program in-memory log buffer byte budget (`log.buffer_size`
    /// after the three-layer merge), `None` = use the daemon global budget.
    #[serde(default)]
    pub log_buffer_bytes: Option<u64>,
    pub health: Option<HealthCheck>,
    /// Optional Linux sandbox. `None` = the table was never declared;
    /// `Some(SandboxSpec { .. all None })` = the explicit `sandbox = {}`.
    pub sandbox: Option<SandboxSpec>,
    /// Definition hash, used by reload to detect changes.
    #[serde(skip)]
    pub hash: u64,
}

#[derive(Debug, Clone)]
pub struct ResolvedApp {
    /// The app name (for a standalone record: the record's file stem).
    pub name: String,
    pub path: PathBuf,
    /// `[app] desc`; `None` when undeclared.
    pub desc: Option<String>,
    pub priority: i32,
    /// True for a **standalone program record** (`app_dir/adhoc/<name>.toml`):
    /// the record is not an app, its programs carry `app = None`, and callers
    /// MUST NOT turn it into an app record (add-standalone-programs D2/D3).
    pub standalone: bool,
    pub programs: Vec<ResolvedProgram>,
}

impl ResolvedProgram {
    /// True when the program belongs to no app (a standalone record).
    pub fn is_standalone(&self) -> bool {
        self.app.is_none()
    }

    /// The owning app name (`None` for a standalone program).
    pub fn owner(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Display label of the owner: the app name, or `-` for a standalone
    /// program (the `ps` APP column's placeholder, glossary spec).
    pub fn owner_label(&self) -> &str {
        self.app.as_deref().unwrap_or("-")
    }
}

/// Value kind for sandbox type errors (`toml::Value` has no `Debug`-free name).
#[cfg(target_os = "linux")]
fn sandbox_value_kind(v: &toml::Value) -> &'static str {
    match v {
        toml::Value::String(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "table",
    }
}

/// `sandbox.cpu`: a finite positive number of cores (fractions allowed).
#[cfg(target_os = "linux")]
fn parse_sandbox_cpu(label: &str, value: &toml::Value) -> Result<f64> {
    let cores = match value {
        toml::Value::Integer(i) => *i as f64,
        toml::Value::Float(f) => *f,
        other => bail!(
            "{label}.cpu: expected a positive number of CPU cores, got {} {other}",
            sandbox_value_kind(other)
        ),
    };
    if !cores.is_finite() || cores <= 0.0 {
        bail!("{label}.cpu: must be a finite positive number of CPU cores, got {value}");
    }
    Ok(cores)
}

/// `sandbox.mem`: a positive byte count or an existing size string.
#[cfg(target_os = "linux")]
fn parse_sandbox_mem(label: &str, value: &toml::Value) -> Result<u64> {
    let bytes = match value {
        toml::Value::Integer(i) => {
            if *i <= 0 {
                bail!("{label}.mem: must be a positive byte count, got {i}");
            }
            *i as u64
        }
        toml::Value::String(s) => {
            parse_size(s).with_context(|| format!("{label}.mem: invalid size {s:?}"))?
        }
        other => bail!(
            "{label}.mem: expected a positive byte count or a size string such as \"512MB\", \
             got {} {other}",
            sandbox_value_kind(other)
        ),
    };
    if bytes == 0 {
        bail!("{label}.mem: must be greater than zero");
    }
    Ok(bytes)
}

/// Parse one `"<absolute directory>:r|rw"` rule and canonicalize the directory.
#[cfg(target_os = "linux")]
fn parse_file_rule(label: &str, entry: &str) -> Result<(PathBuf, FileRuleAccess)> {
    let legal = "use an existing absolute directory plus `:r` or `:rw`";
    let (raw_path, raw_access) = entry
        .rsplit_once(':')
        .with_context(|| format!("{label}.file: {entry:?} has no access suffix; {legal}"))?;
    let access = match raw_access {
        "r" => FileRuleAccess::Read,
        "rw" => FileRuleAccess::ReadWrite,
        other => bail!("{label}.file: unknown access {other:?}; {legal}"),
    };
    if raw_path.is_empty() {
        bail!("{label}.file: empty path; {legal}");
    }
    let path = Path::new(raw_path);
    if !path.is_absolute() {
        bail!("{label}.file: {raw_path:?} is not an absolute path; {legal}");
    }
    let canonical = std::fs::canonicalize(path).with_context(|| {
        format!("{label}.file: cannot resolve {raw_path:?} (it must exist and be a directory)")
    })?;
    if !canonical.is_dir() {
        bail!("{label}.file: {raw_path:?} is not a directory; {legal}");
    }
    Ok((canonical, access))
}

/// Validate `sandbox.file` entries and merge duplicates to the wider right.
/// The result is ordered by canonical path, independent of writing order.
#[cfg(target_os = "linux")]
fn parse_file_rules(label: &str, entries: &[String]) -> Result<Vec<FileRule>> {
    let mut merged: BTreeMap<PathBuf, FileRuleAccess> = BTreeMap::new();
    for entry in entries {
        let (path, access) = parse_file_rule(label, entry)?;
        merged
            .entry(path)
            .and_modify(|current| *current = (*current).max(access))
            .or_insert(access);
    }
    Ok(merged
        .into_iter()
        .map(|(path, access)| FileRule { path, access })
        .collect())
}

#[cfg(target_os = "linux")]
fn resolve_sandbox(prog_name: &str, raw: Option<&SandboxRaw>) -> Result<Option<SandboxSpec>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let label = format!("program[{prog_name}].sandbox");
    let cpu = raw
        .cpu
        .as_ref()
        .map(|v| parse_sandbox_cpu(&label, v))
        .transpose()?;
    let mem = raw
        .mem
        .as_ref()
        .map(|v| parse_sandbox_mem(&label, v))
        .transpose()?;
    let file = raw
        .file
        .as_deref()
        .map(|entries| parse_file_rules(&label, entries))
        .transpose()?;
    Ok(Some(SandboxSpec { cpu, mem, file }))
}

/// The sandbox is Linux-only, so the table is refused on every other
/// platform — including the empty `sandbox = {}` (configuration spec).
#[cfg(not(target_os = "linux"))]
fn resolve_sandbox(prog_name: &str, raw: Option<&SandboxRaw>) -> Result<Option<SandboxSpec>> {
    if raw.is_some() {
        bail!(
            "program[{prog_name}].sandbox is only supported on Linux; remove the table on this \
             platform"
        );
    }
    Ok(None)
}

fn parse_health(s: &str, raw: &ProgramRaw) -> Result<HealthCheck> {
    let kind = if s.starts_with("http://") || s.starts_with("https://") {
        HealthKind::Http { url: s.to_string() }
    } else if let Some(addr) = s.strip_prefix("tcp://") {
        if addr
            .rsplit_once(':')
            .map(|(_, p)| p.parse::<u16>())
            .transpose()?
            .is_none()
        {
            bail!("health_check tcp address must be host:port, got {s:?}");
        }
        HealthKind::Tcp {
            addr: addr.to_string(),
        }
    } else {
        let mut parts = split_command(s);
        if parts.is_empty() {
            bail!("health_check is empty");
        }
        let command = parts.remove(0);
        HealthKind::Exec {
            command,
            args: parts,
        }
    };
    Ok(HealthCheck {
        kind,
        interval: raw.health_interval.unwrap_or(10.0),
        timeout: raw.health_timeout.unwrap_or(2.0),
        retries: raw.health_retries.unwrap_or(3),
        start_period: raw.health_start_period.unwrap_or(5.0),
    })
}

fn def_hash(p: &ResolvedProgram) -> u64 {
    use std::hash::{Hash, Hasher};
    let json = serde_json::to_string(p).unwrap_or_default();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    json.hash(&mut h);
    h.finish()
}

/// Resolve one `[program.<name>]` entry against the `[app]` layer and the
/// daemon `[app-default]` layer (highest priority first).
///
/// `app_name` labels the `[app]` layer in error messages (the record name for
/// a standalone record); `owner` is the app the program belongs to — `None`
/// for a standalone program, whose record's `[app]` table is metadata plus
/// fallback defaults only.
pub fn resolve_program(
    app_name: &str,
    owner: Option<&str>,
    prog_name: &str,
    raw: &ProgramRaw,
    meta: Option<&AppMeta>,
    defaults: Option<&AppDefaults>,
    base_dir: &Path,
) -> Result<ResolvedProgram> {
    if !is_valid_name(prog_name) {
        bail!("program name {prog_name:?} is invalid: {NAME_RULE}");
    }
    let command_raw = raw
        .command
        .clone()
        .with_context(|| format!("program[{prog_name}]: command is required"))?;
    let (command, args) = match (&raw.args, command_raw.contains(char::is_whitespace)) {
        (Some(_), true) => bail!(
            "program[{prog_name}]: single-line command and explicit args are mutually exclusive"
        ),
        (Some(a), false) => (command_raw, a.clone()),
        (None, true) => {
            let mut parts = split_command(&command_raw);
            if parts.is_empty() {
                bail!("program[{prog_name}]: command is empty");
            }
            let c = parts.remove(0);
            (c, parts)
        }
        (None, false) => (command_raw, vec![]),
    };

    // Single startup/restart policy: the new `restart` field wins, the
    // deprecated aliases merge in per layer (same-layer mixing is rejected),
    // and the cascade bottoms out at the built-in default `no`. Every layer is
    // validated even when a higher layer shadows it: an ambiguous layer is a
    // config error regardless of what wins.
    let program_layer = merge_layer_restart(
        &format!("program[{prog_name}]"),
        raw.restart,
        None,
        raw.autorestart,
    )?;
    let app_layer = merge_layer_restart(
        &format!("app[{app_name}]"),
        meta.and_then(|m| m.restart),
        meta.and_then(|m| m.autostart),
        meta.and_then(|m| m.autorestart),
    )?;
    let defaults_layer = merge_layer_restart(
        "[app-default]",
        defaults.and_then(|d| d.restart),
        defaults.and_then(|d| d.autostart),
        defaults.and_then(|d| d.autorestart),
    )?;
    let restart = program_layer
        .or(app_layer)
        .or(defaults_layer)
        .unwrap_or(DEFAULT_RESTART);
    let exit_codes = raw
        .exit_codes
        .clone()
        .or(meta.as_ref().and_then(|m| m.exit_codes.clone()))
        .or(defaults.and_then(|d| d.exit_codes.clone()))
        .unwrap_or(vec![0]);
    let restart_backoff = raw
        .restart_backoff
        .or(meta.as_ref().and_then(|m| m.restart_backoff))
        .or(defaults.and_then(|d| d.restart_backoff))
        .unwrap_or(1.0);
    let max_restart_backoff = raw
        .max_restart_backoff
        .or(meta.as_ref().and_then(|m| m.max_restart_backoff))
        .or(defaults.and_then(|d| d.max_restart_backoff))
        .unwrap_or(30.0)
        .max(restart_backoff);
    let max_restarts = raw
        .max_restarts
        .or(meta.as_ref().and_then(|m| m.max_restarts))
        .or(defaults.and_then(|d| d.max_restarts))
        .unwrap_or(0);
    let backoff_reset_after = raw
        .backoff_reset_after
        .or(meta.as_ref().and_then(|m| m.backoff_reset_after))
        .or(defaults.and_then(|d| d.backoff_reset_after))
        .unwrap_or(60.0);
    // Built-in default startsecs (run-daemon-first D9/process-management):
    // a program must survive 3s to count as started. Any explicit layer
    // (program / app / app-default) still overrides this.
    let startsecs = raw
        .startsecs
        .or(meta.as_ref().and_then(|m| m.startsecs))
        .or(defaults.and_then(|d| d.startsecs))
        .unwrap_or(3.0);
    let startretries = raw
        .startretries
        .or(meta.as_ref().and_then(|m| m.startretries))
        .or(defaults.and_then(|d| d.startretries))
        .unwrap_or(3);
    let stop_timeout = raw
        .stop_timeout
        .or(meta.as_ref().and_then(|m| m.stop_timeout))
        .or(defaults.and_then(|d| d.stop_timeout))
        .unwrap_or(10.0);
    let restart_on_unhealthy = raw
        .restart_on_unhealthy
        .or(meta.as_ref().and_then(|m| m.restart_on_unhealthy))
        .or(defaults.and_then(|d| d.restart_on_unhealthy))
        .unwrap_or(false);
    let log_max_size = raw
        .log
        .as_ref()
        .and_then(|l| l.max_size.clone())
        .or_else(|| {
            meta.and_then(|m| m.log.as_ref())
                .and_then(|l| l.max_size.clone())
        })
        .or_else(|| {
            defaults
                .and_then(|d| d.log.as_ref())
                .and_then(|l| l.max_size.clone())
        })
        .map(|s| parse_size(&s))
        .transpose()?;
    // Rotation is on by default; "0" is the explicit opt-out (max_size None).
    let log_max_size = match log_max_size {
        Some(0) => None,
        Some(n) => Some(n),
        None => Some(DEFAULT_LOG_MAX_SIZE),
    };
    let log_rotate_keep = raw
        .log
        .as_ref()
        .and_then(|l| l.keep)
        .or_else(|| meta.and_then(|m| m.log.as_ref()).and_then(|l| l.keep))
        .or_else(|| defaults.and_then(|d| d.log.as_ref()).and_then(|l| l.keep))
        .unwrap_or(DEFAULT_LOG_ROTATE_KEEP);
    // `file` merges field-wise across the same layers (program > app >
    // app-default); `None` means the host default decides at construction.
    let log_file = raw
        .log
        .as_ref()
        .and_then(|l| l.file)
        .or_else(|| meta.and_then(|m| m.log.as_ref()).and_then(|l| l.file))
        .or_else(|| defaults.and_then(|d| d.log.as_ref()).and_then(|l| l.file));
    // `buffer_size` merges field-wise like max_size/keep. Every layer is
    // parsed (even a shadowed one) so an invalid [app]/[app-default] value is
    // rejected at resolve/validate time, not silently ignored.
    let program_buffer = raw
        .log
        .as_ref()
        .and_then(|l| l.buffer_size.as_deref())
        .map(|s| {
            parse_log_buffer_size(s)
                .with_context(|| format!("program[{prog_name}].log.buffer_size: {s:?}"))
        })
        .transpose()?;
    let app_buffer = meta
        .and_then(|m| m.log.as_ref())
        .and_then(|l| l.buffer_size.as_deref())
        .map(|s| {
            parse_log_buffer_size(s)
                .with_context(|| format!("app[{app_name}].log.buffer_size: {s:?}"))
        })
        .transpose()?;
    let defaults_buffer = defaults
        .and_then(|d| d.log.as_ref())
        .and_then(|l| l.buffer_size.as_deref())
        .map(|s| {
            parse_log_buffer_size(s)
                .with_context(|| format!("[app-default].log.buffer_size: {s:?}"))
        })
        .transpose()?;
    let log_buffer_bytes = program_buffer.or(app_buffer).or(defaults_buffer);

    if restart_backoff <= 0.0 {
        bail!("program[{prog_name}]: restart_backoff must be > 0");
    }
    if stop_timeout < 0.0 || startsecs < 0.0 || backoff_reset_after < 0.0 {
        bail!("program[{prog_name}]: negative timeout values are not allowed");
    }
    if let Some(msg) = legacy_log_keys_error(
        &format!("program[{prog_name}]"),
        raw.log_max_size.as_ref(),
        raw.log_rotate_keep.as_ref(),
    ) {
        bail!("{msg}");
    }
    validate_desc(&format!("program[{prog_name}]"), raw.desc.as_deref())?;

    let health = match &raw.health_check {
        Some(s) => Some(
            parse_health(s, raw)
                .with_context(|| format!("program[{prog_name}]: invalid health_check"))?,
        ),
        None => None,
    };

    let work_dir = match &raw.work_dir {
        Some(w) => resolve_path(w, base_dir),
        None => base_dir.to_path_buf(),
    };
    let env = raw.env.clone().unwrap_or_default();
    let depends_on = raw.depends_on.clone().unwrap_or_default();
    let (user, group, umask) = resolve_identity(prog_name, raw)?;
    let sandbox = resolve_sandbox(prog_name, raw.sandbox.as_ref())?;

    // Custom actions: validate the name (charset + reserved words), the
    // command (non-empty, variable names known) and the timeout (> 0) at
    // resolve time so `validate`/`reload` fail fast (configuration spec).
    let mut actions = BTreeMap::new();
    for (aname, araw) in &raw.action {
        if !is_valid_name(aname) {
            bail!("program[{prog_name}] action name {aname:?} is invalid: {NAME_RULE}");
        }
        if RESERVED_ACTIONS.contains(&aname.as_str()) {
            bail!(
                "program[{prog_name}] action name {aname:?} is reserved (built-in action names \
                 {} cannot be redefined)",
                RESERVED_ACTIONS.join(", ")
            );
        }
        if araw.command.trim().is_empty() {
            bail!("program[{prog_name}] action[{aname}]: command must not be empty");
        }
        let timeout = match araw.timeout {
            Some(0) => bail!("program[{prog_name}] action[{aname}]: timeout must be > 0"),
            Some(t) => t,
            None => DEFAULT_ACTION_TIMEOUT,
        };
        let unknown = unknown_action_vars(&araw.command);
        if !unknown.is_empty() {
            bail!(
                "program[{prog_name}] action[{aname}]: unknown action variable(s): {}",
                unknown.join(", ")
            );
        }
        actions.insert(
            aname.clone(),
            ResolvedAction {
                command: araw.command.clone(),
                timeout,
            },
        );
    }

    let p = ResolvedProgram {
        app: owner.map(str::to_string),
        name: prog_name.to_string(),
        desc: raw.desc.clone(),
        command,
        args,
        actions,
        work_dir,
        env,
        user,
        group,
        umask,
        depends_on,
        restart,
        exit_codes,
        restart_backoff,
        max_restart_backoff,
        max_restarts,
        backoff_reset_after,
        startsecs,
        startretries,
        stop_timeout,
        restart_on_unhealthy,
        log_max_size,
        log_rotate_keep,
        log_file,
        log_buffer_bytes,
        health,
        sandbox,
        hash: 0,
    };
    Ok(ResolvedProgram {
        hash: def_hash(&p),
        ..p
    })
}

/// Resolve a whole app config file.
pub fn resolve_app(
    name: &str,
    path: &Path,
    raw: &AppRaw,
    defaults: Option<&AppDefaults>,
) -> Result<ResolvedApp> {
    resolve_record(name, Some(name), path, raw, defaults)
}

/// Resolve a whole **standalone program record** (`app_dir/adhoc/<name>.toml`,
/// add-standalone-programs D2).
///
/// The record name (the file stem) is the program-facing name; the field
/// merging is exactly [`resolve_app`]'s, but every program's owner is `None`
/// and the result is flagged `standalone = true`. An older record's `[app]`
/// table is therefore only a metadata/fallback source: its `desc` is
/// kept, and its `restart` / `restart_backoff` / … values apply only where the
/// program table did not set them. Callers MUST NOT turn the result into an
/// app record.
pub fn resolve_standalone(
    path: &Path,
    raw: &AppRaw,
    defaults: Option<&AppDefaults>,
) -> Result<ResolvedApp> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .with_context(|| {
            format!(
                "cannot derive a program name from the record path {}",
                path.display()
            )
        })?;
    resolve_record(name, None, path, raw, defaults)
}

/// Shared body of [`resolve_app`] / [`resolve_standalone`]: identical field
/// merging, differing only in program ownership and the `standalone` flag.
fn resolve_record(
    name: &str,
    owner: Option<&str>,
    path: &Path,
    raw: &AppRaw,
    defaults: Option<&AppDefaults>,
) -> Result<ResolvedApp> {
    if !is_valid_name(name) {
        let what = if owner.is_some() {
            "app name"
        } else {
            "standalone record name"
        };
        bail!("{what} {name:?} is invalid: {NAME_RULE}");
    }
    let meta = raw.app.as_ref();
    if let Some(m) = meta {
        validate_app_identity(name, owner.is_some(), m)?;
    }
    let priority = meta
        .and_then(|m| m.priority)
        .or(defaults.and_then(|d| d.priority))
        .unwrap_or(0);
    if let Some(l) = meta {
        let mut errors = Vec::new();
        check_level_defaults(&format!("app[{name}]"), &l.as_defaults(), &mut errors);
        if !errors.is_empty() {
            bail!("app[{name}]: {}", errors.join("; "));
        }
    }
    let mut programs = raw
        .program
        .iter()
        .map(|(pname, praw)| {
            resolve_program(
                name,
                owner,
                pname,
                praw,
                meta,
                defaults,
                &path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    // A standalone record is not an app: its `[app]` table is metadata only,
    // and an older record's `[app] desc` is that program's description. Fold
    // it into every program that does not declare its own `desc` (design D3):
    // the projection then needs no standalone-only branch.
    if owner.is_none() {
        let record_desc = meta.and_then(|m| m.desc.clone());
        for p in &mut programs {
            if p.desc.is_none() {
                p.desc = record_desc.clone();
            }
        }
    }
    Ok(ResolvedApp {
        name: name.to_string(),
        path: path.to_path_buf(),
        desc: meta.and_then(|m| m.desc.clone()),
        priority,
        standalone: owner.is_none(),
        programs,
    })
}

/// Max characters of `[app] desc` / `[program.*] desc` (configuration spec).
const DESC_MAX_CHARS: usize = 2048;

/// The one `desc` rule shared by the app layer and the program layer
/// (unify-name-desc D2): at most [`DESC_MAX_CHARS`] characters, newlines
/// allowed, no other control character.
fn validate_desc(label: &str, desc: Option<&str>) -> Result<()> {
    let Some(desc) = desc else {
        return Ok(());
    };
    let bad = desc.chars().count() > DESC_MAX_CHARS
        || desc
            .chars()
            .any(|c| c != '\n' && (c.is_control() || c == '\r'));
    if bad {
        bail!(
            "{label}: `desc` must be at most {DESC_MAX_CHARS} characters and contain no \
             control characters other than newlines"
        );
    }
    Ok(())
}

/// Validate the `[app]` identity keys against one record (design D1/D2).
/// `is_app` is `false` for an `app_dir/adhoc/` standalone record, which is
/// not an app and only accepts `desc`.
fn validate_app_identity(name: &str, is_app: bool, meta: &AppMeta) -> Result<()> {
    let label = if is_app {
        format!("app[{name}]")
    } else {
        format!("standalone record[{name}]")
    };
    // The old key is a hard break with an actionable rewrite (D1).
    if let Some(v) = &meta.description {
        bail!("{label}: `description` was renamed to `desc` — rewrite it as desc = {v}");
    }
    if !is_app {
        if meta.id.is_some() || meta.name.is_some() {
            bail!(
                "{label} is not an app: its [app] table only accepts `desc` \
                 (name / id are app identity)"
            );
        }
    } else {
        // `id` is gone: the app name is the record file stem (D1).
        if let Some(v) = &meta.id {
            bail!(
                "{label}: `id` was removed — the app name is the registration record's file \
                 name ({name:?}); delete this key, or rewrite it as name = \"{name}\" \
                 (was id = {v})"
            );
        }
        if let Some(declared) = &meta.name {
            let declared = declared.trim();
            // A display-name-style value lands here first, so the hint points
            // at `desc` instead of only at the charset (design D1).
            if declared != name {
                bail!(
                    "{label}: the config declares name = {declared:?} but the app name (the \
                     registration record's file stem) is {name:?}; change the declared name to \
                     {name:?}, or rename the record file to {declared}.toml — text meant only for \
                     display belongs in `desc`"
                );
            }
            if !is_valid_name(declared) {
                bail!("{label}: app name {declared:?} is invalid: {NAME_RULE}");
            }
        }
    }
    validate_desc(&label, meta.desc.as_deref())
}

impl AppMeta {
    /// View this metadata as the "defaults" layer for shared checks.
    pub fn as_defaults(&self) -> AppDefaults {
        AppDefaults {
            restart: self.restart,
            autostart: self.autostart,
            priority: self.priority,
            autorestart: self.autorestart,
            exit_codes: self.exit_codes.clone(),
            restart_backoff: self.restart_backoff,
            max_restart_backoff: self.max_restart_backoff,
            max_restarts: self.max_restarts,
            backoff_reset_after: self.backoff_reset_after,
            startsecs: self.startsecs,
            startretries: self.startretries,
            stop_timeout: self.stop_timeout,
            restart_on_unhealthy: self.restart_on_unhealthy,
            log: self.log.clone(),
            log_max_size: self.log_max_size.clone(),
            log_rotate_keep: self.log_rotate_keep.clone(),
            sandbox: self.sandbox.clone(),
        }
    }
}

/// Owner label for cross-record diagnostics: an app or a standalone record.
fn record_label(a: &ResolvedApp) -> String {
    if a.standalone {
        format!("standalone record {:?}", a.name)
    } else {
        format!("app {:?}", a.name)
    }
}

/// Cross-app validation: program-name uniqueness (apps **and** standalone
/// records, add-standalone-programs 1.4), the standalone-name/app-name
/// non-collision invariant, dependency existence and dependency cycles.
pub fn validate_all(apps: &[ResolvedApp]) -> Result<()> {
    let mut errors = Vec::new();
    let mut owners: HashMap<&str, String> = HashMap::new();
    for a in apps {
        let label = record_label(a);
        for p in &a.programs {
            if let Some(prev) = owners.insert(p.name.as_str(), label.clone()) {
                errors.push(format!(
                    "program name {:?} is duplicated between {prev} and {label}",
                    p.name
                ));
            }
        }
    }
    // A standalone record name (and every standalone program name) must not
    // collide with an app name: single-token addressing would be ambiguous
    // (glossary 标识符不变量).
    let app_names: HashSet<&str> = apps
        .iter()
        .filter(|a| !a.standalone)
        .map(|a| a.name.as_str())
        .collect();
    for s in apps.iter().filter(|a| a.standalone) {
        let mut names: Vec<&str> = vec![s.name.as_str()];
        names.extend(s.programs.iter().map(|p| p.name.as_str()));
        names.sort_unstable();
        names.dedup();
        for name in names {
            if app_names.contains(name) {
                errors.push(format!(
                    "standalone program name {name:?} conflicts with an app of the same name; \
                     names must be globally unique"
                ));
            }
        }
    }
    // dependency existence + cycle detection (iterative DFS)
    let all: HashMap<&str, &ResolvedProgram> = apps
        .iter()
        .flat_map(|a| a.programs.iter().map(move |p| (p.name.as_str(), p)))
        .collect();
    let mut state: HashMap<&str, u8> = HashMap::new(); // 0=unvisited 1=visiting 2=done
    for start in all.keys() {
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        while let Some((node, i)) = stack.pop() {
            let st = state.entry(node).or_insert(0);
            if i == 0 {
                if *st == 1 {
                    errors.push(format!(
                        "dependency cycle detected through program {node:?}"
                    ));
                    stack.clear();
                    break;
                }
                *st = 1;
            }
            let deps = all
                .get(node)
                .map(|p| p.depends_on.as_slice())
                .unwrap_or(&[]);
            if let Some(next) = deps.get(i) {
                stack.push((node, i + 1));
                match all.get(next.as_str()) {
                    Some(_) => {
                        let s = state.entry(next.as_str()).or_insert(0);
                        if *s != 2 {
                            stack.push((next.as_str(), 0));
                        }
                    }
                    None => {
                        errors.push(format!(
                            "program {node:?} depends on unknown program {next:?}"
                        ));
                    }
                }
            } else {
                state.insert(node, 2);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("{}", errors.join("; "));
    }
}

// ---------------------------------------------------------------------------
// declaration rendering (add-compose-up D2)
// ---------------------------------------------------------------------------

// The declaration filename lives in the crate root (lib.rs) so integration
// tests and xtask share the same fact; re-exported for existing callers.
pub use appkeeper::DECLARATION_FILE;

/// App names that can never be used because they are CLI keywords. `all` is
/// the apply-all keyword (apply-workflow spec); defined here so the
/// declaration renderer enforces it without depending on upper layers.
pub const RESERVED_APP_NAMES: [&str; 1] = ["all"];

/// The declaration's built-in variables (`${CURDIR}`, `${PWD}`, `${USER}`),
/// computed in the CLI process and merged UNDER the caller's `-e/--env` values
/// by both `ak dev` and `ak compose up` (add-declaration-builtin-vars D1-D3).
///
/// `CURDIR` is the declaration file's directory (`base_dir`, already
/// canonicalized by the caller); `PWD` is the invoking process's working
/// directory; `USER` is the caller's account name. `PWD` / `USER` are omitted
/// when the environment cannot provide them, so the placeholder stays verbatim
/// instead of degrading to an empty (and therefore wrong) path.
///
/// Computed client-side because `compose up` renders inside the daemon: the
/// daemon's cwd and service account are not the caller's (D1).
pub fn declaration_builtin_vars(base_dir: &Path) -> BTreeMap<String, String> {
    declaration_builtin_vars_from(base_dir, std::env::current_dir().ok(), caller_user_name())
}

/// The pure core of [`declaration_builtin_vars`]: the environment lookups are
/// parameters so the "not available → not injected" rule is testable without
/// mutating the process environment.
fn declaration_builtin_vars_from(
    base_dir: &Path,
    pwd: Option<PathBuf>,
    user: Option<String>,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("CURDIR".to_string(), declaration_path_var(base_dir));
    if let Some(pwd) = pwd {
        vars.insert("PWD".to_string(), declaration_path_var(&pwd));
    }
    if let Some(user) = user.filter(|u| !u.is_empty()) {
        vars.insert("USER".to_string(), user);
    }
    vars
}

/// A path-valued built-in as it is substituted into TOML basic strings.
/// Windows paths use `\`, which TOML basic strings reject as an escape
/// (`Invalid hex value`); `/` is accepted by `Path` / `Command` there, so
/// normalize. unix separators are already `/`.
fn declaration_path_var(p: &Path) -> String {
    let s = display_absolute(p.to_path_buf()).display().to_string();
    #[cfg(windows)]
    let s = s.replace('\\', "/");
    s
}

/// The invoking user's account name: unix `USER` then `LOGNAME`, Windows
/// `USERNAME`. `None` when unset or empty.
#[cfg(unix)]
fn caller_user_name() -> Option<String> {
    non_empty_var("USER").or_else(|| non_empty_var("LOGNAME"))
}

#[cfg(windows)]
fn caller_user_name() -> Option<String> {
    non_empty_var("USERNAME")
}

fn non_empty_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Substitute caller-supplied `-e/--env NAME=VALUE` values into declaration
/// text before it is parsed (`ak compose up -e`).
///
/// Syntax: `${NAME}` and `${NAME:-default}`. A name the caller did not supply
/// is left verbatim — the same "unknown variables belong to the shell" rule
/// the action layer uses, so a declaration may hand `${HOME}` through
/// untouched. Known-domain spawn-time variables (`${program.<p>.pid}`,
/// `${daemon.socket}`, …) are likewise preserved for the run-time layer.
/// `$$` is a literal `$` (so `$${NAME}` reaches the shell unchanged).
pub fn substitute_declaration_vars(text: &str, vars: &BTreeMap<String, String>) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(dollar) = rest.find('$') {
        out.push_str(&rest[..dollar]);
        let after = &rest[dollar + 1..];
        if let Some(tail) = after.strip_prefix('$') {
            out.push('$');
            rest = tail;
            continue;
        }
        let Some(body) = after.strip_prefix('{') else {
            out.push('$');
            rest = after;
            continue;
        };
        let Some(end) = body.find('}') else {
            bail!("unterminated ${{...}} in the declaration (missing `}}`)");
        };
        let raw = &body[..end];
        rest = &body[end + 1..];
        // Spawn-time action placeholders stay for the run-time substitution.
        if parse_var_ref(raw).is_some() {
            out.push_str("${");
            out.push_str(raw);
            out.push('}');
            continue;
        }
        let (key, default) = match raw.split_once(":-") {
            Some((k, d)) => (k, Some(d)),
            None => (raw, None),
        };
        if !is_valid_var_name(key) {
            bail!(
                "invalid variable name in the declaration: ${{{raw}}} (allowed: letters, digits \
                 and `_`, not starting with a digit)"
            );
        }
        match vars.get(key) {
            Some(v) => out.push_str(v),
            // Not supplied: leave it verbatim, exactly like the action-layer
            // substitution — a declaration may legitimately hand `${HOME}` (or
            // any other shell variable) to the program. `-e` only fills in the
            // names it was given.
            None => match default {
                Some(d) => out.push_str(d),
                None => {
                    out.push_str("${");
                    out.push_str(raw);
                    out.push('}');
                }
            },
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// A `-e/--env` variable name: the shape of an environment variable name.
fn is_valid_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Render a `appkeeper.toml` declaration into the canonical registration
/// snapshot (add-compose-up task 2.1/2.2):
///
/// 1. parse (`AppRaw`, unknown fields rejected, at least one `[program.*]`);
/// 2. validate with the same rules the registry applies — app name charset
///    and reserved words, single-line-command/`args` mutual exclusion,
///    dependency existence and intra-declaration cycles (`resolve_app` +
///    `validate_all`; cross-app conflicts are the caller's job against the
///    live registry);
/// 3. absolutize relative `work_dir`s against `base_dir` (the declaration
///    file's directory) and resolve each command's first token to an absolute
///    path: a path-bearing token is canonicalized, a bare name is looked up on
///    the CALLER's `PATH` (`caller_path`, `None` = the process env);
/// 4. serialize the normalized snapshot (first token absolute + explicit
///    `args` array — structurally identical to the run scaffold's product; a
///    whitespaceful command path falls back to the quoted single-line form so
///    the text round-trips through [`resolve_program`]).
///
/// Pure: no disk writes and no process changes; the same inputs always yield
/// byte-identical output (BTreeMap key order), which is what makes the
/// byte-comparison against an existing record meaningful. The rendered text
/// is BOTH the comparison baseline and the bytes that land on disk.
///
/// Test-only convenience for the no-variable render: production paths always go
/// through [`render_declaration_with_vars`] (the `-e` values may legitimately be
/// empty).
#[cfg(test)]
pub fn render_declaration(
    text: &str,
    base_dir: &Path,
    name: &str,
    caller_path: Option<&std::ffi::OsStr>,
) -> Result<String> {
    render_declaration_with_vars(text, base_dir, name, caller_path, &BTreeMap::new())
}

/// The declaration render with caller-supplied `-e/--env NAME=VALUE` values —
/// the production entry point (add-compose-up D8).
/// Substitution runs on the declaration TEXT before parsing, so the values
/// reach every field (command, args, work_dir, env, …) and the render stays
/// the single source of truth (design D2). The values are per-invocation and
/// never persisted.
pub fn render_declaration_with_vars(
    text: &str,
    base_dir: &Path,
    name: &str,
    caller_path: Option<&std::ffi::OsStr>,
    vars: &BTreeMap<String, String>,
) -> Result<String> {
    // Runs even with no `-e` at all: `${NAME:-default}` owes its default to
    // "no value passed", which is every name when the map is empty.
    let text = substitute_declaration_vars(text, vars)?;
    let text: &str = &text;
    if !is_valid_name(name) {
        bail!("app name {name:?} is invalid: {NAME_RULE}");
    }
    if RESERVED_APP_NAMES.contains(&name) {
        bail!(
            "app name {name:?} is reserved: `ak apply all` means apply-all; choose another --name"
        );
    }
    let raw: AppRaw = toml::from_str(text)
        .with_context(|| format!("failed to parse the declaration for app {name:?}"))?;
    // The declared `[app] name` pins the identity: the request's app name must
    // match it (unify-name-desc: 「声明的 [app] name 与请求的应用名不一致」).
    if let Some(declared) = raw.app.as_ref().and_then(|m| m.name.as_deref())
        && declared.trim() != name
    {
        bail!(
            "the declaration declares [app] name = {:?} but the request names the app {:?}; \
             they must match",
            declared.trim(),
            name
        );
    }
    if raw.program.is_empty() {
        bail!("the declaration for app {name:?} has no [program.*] tables");
    }
    // Synthetic path: only its parent (= base_dir) matters — `resolve_app`
    // resolves relative program paths against the config file's directory.
    // Nothing is ever read from or written to this path.
    let synthetic = base_dir.join(DECLARATION_FILE);
    let resolved = resolve_app(name, &synthetic, &raw, None)?;
    // Dependency existence + cycles within the declaration.
    validate_all(std::slice::from_ref(&resolved))?;

    let mut programs = BTreeMap::new();
    for rp in &resolved.programs {
        let abs = resolve_command_on(caller_path, &rp.command)?;
        let command_str = abs.display().to_string();
        // A whitespaceful absolute path cannot round-trip as `command` +
        // explicit `args` (the two are mutually exclusive on re-read), so it
        // falls back to the quoted single-line form — the same shape the run
        // scaffold uses for such paths.
        let (command, args) = if command_str.contains(char::is_whitespace) {
            (render_single_line_command(&command_str, &rp.args)?, None)
        } else {
            (command_str, (!rp.args.is_empty()).then(|| rp.args.clone()))
        };
        // Preserve every other declared field verbatim; the effective
        // work_dir (base_dir when undeclared) is written explicitly so the
        // snapshot is self-contained and deterministic.
        let mut praw = raw.program.get(&rp.name).cloned().unwrap_or_default();
        praw.command = Some(command);
        praw.args = args;
        praw.work_dir = Some(rp.work_dir.clone());
        programs.insert(rp.name.clone(), praw);
    }
    let snapshot = AppRaw {
        app: raw.app.clone(),
        program: programs,
    };
    toml::to_string_pretty(&snapshot).context("failed to render the declaration snapshot")
}

/// The identity argument `ak dev` renders a declaration with (design D8): the
/// declared `[app] name` when present, otherwise the declaration directory's
/// name. It is deliberately NOT compared with the directory name — that
/// consistency rule belongs to registration records, and `ak dev` creates
/// none. The result still has to pass the shared name rules (charset and the
/// reserved word `all`).
pub fn dev_entry_name(declared: Option<&str>, dir: &Path) -> Result<String> {
    let fallback = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());
    let name = match declared {
        Some(declared) => declared.trim().to_string(),
        None => fallback,
    };
    if RESERVED_APP_NAMES.contains(&name.as_str()) {
        bail!(
            "app name {name:?} is reserved (`ak apply all` means apply-all); declare another \
             [app] name"
        );
    }
    if !is_valid_name(&name) {
        bail!(
            "app name {name:?} is invalid: {NAME_RULE} — declare a valid [app] name in the \
             declaration"
        );
    }
    Ok(name)
}

/// One declaration prepared for a foreground run (`ak dev`): the resolved app
/// plus the declarative features the foreground CLI does not act on itself
/// (design D6/D9), so the CLI can explain each once on stderr.
#[derive(Debug)]
pub struct ForegroundDeclaration {
    pub app: ResolvedApp,
    /// True when any `[program.*.action.*]` table is declared: `ak dev` runs
    /// none of them on this terminal. They stay executable through the dev
    /// console (`POST /api/programs/{name}/actions/{action}`), so this only
    /// drives the note that says where to run them.
    pub ignores_actions: bool,
}

/// Resolve a declaration entirely in memory for foreground execution
/// (design D8): the same `-e/--env` substitution, parse validation, field
/// resolution and relative-path absolutization as `compose up`, but no
/// snapshot is serialized and nothing is written.
///
/// Differences from [`render_declaration_with_vars`]: the app is returned as
/// a [`ResolvedApp`] instead of a TOML snapshot, and each command's first
/// token is resolved to an absolute path in place (the spawn path uses the
/// resolved definition directly, so no round-trip through the single-line
/// form is needed).
pub fn resolve_declaration_for_run(
    text: &str,
    base_dir: &Path,
    name: &str,
    caller_path: Option<&std::ffi::OsStr>,
    vars: &BTreeMap<String, String>,
    defaults: Option<&AppDefaults>,
) -> Result<ForegroundDeclaration> {
    let text = substitute_declaration_vars(text, vars)?;
    let raw: AppRaw = toml::from_str(&text)
        .with_context(|| format!("failed to parse the declaration for app {name:?}"))?;
    if raw.program.is_empty() {
        bail!("the declaration for app {name:?} has no [program.*] tables");
    }
    // Synthetic path: only its parent (= base_dir) matters — `resolve_app`
    // resolves relative program paths against the config file's directory.
    let synthetic = base_dir.join(DECLARATION_FILE);
    let mut app = resolve_app(name, &synthetic, &raw, defaults)?;
    // Dependency existence + cycles within this declaration.
    validate_all(std::slice::from_ref(&app))?;
    for p in &mut app.programs {
        let abs = resolve_command_on(caller_path, &p.command)?;
        p.command = abs.display().to_string();
    }
    let ignores_actions = raw.program.values().any(|p| !p.action.is_empty());
    Ok(ForegroundDeclaration {
        app,
        ignores_actions,
    })
}

// ---------------------------------------------------------------------------
// legacy (v0.1) config import
// ---------------------------------------------------------------------------

pub fn looks_legacy(text: &str) -> bool {
    text.contains("[[program]]")
}

#[derive(Debug, Deserialize)]
struct LegacyFile {
    #[serde(default)]
    daemon: Option<toml::Table>,
    #[serde(default)]
    program: Vec<LegacyProgram>,
}

#[derive(Debug, Deserialize)]
struct LegacyProgram {
    name: String,
    command: String,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    environment: Option<BTreeMap<String, String>>,
    #[serde(default)]
    autorestart: Option<toml::Value>,
    #[serde(default)]
    restart_backoff: Option<f64>,
    #[serde(default)]
    max_restart_backoff: Option<f64>,
    #[serde(default)]
    max_restarts: Option<u32>,
    #[serde(default)]
    stop_timeout: Option<f64>,
    #[serde(default)]
    backoff_reset_after: Option<f64>,
}

pub struct LegacyImport {
    pub app_name: String,
    pub new_file: PathBuf,
    pub daemon_hint: Vec<String>,
}

/// Convert a v0.1 single-file config into a new-shape `appkeeper.toml` next to
/// it. The original file is never modified.
pub fn import_legacy(legacy_path: &Path) -> Result<LegacyImport> {
    let text = std::fs::read_to_string(legacy_path)
        .with_context(|| format!("failed to read {}", legacy_path.display()))?;
    let file: LegacyFile = toml::from_str(&text)
        .with_context(|| format!("failed to parse legacy config {}", legacy_path.display()))?;
    if file.program.is_empty() {
        bail!("legacy config has no [[program]] entries");
    }
    let dir = legacy_path.parent().unwrap_or(Path::new("."));
    let new_file = dir.join(DECLARATION_FILE);
    if new_file.exists() {
        bail!(
            "{} already exists; refusing to overwrite during legacy import",
            new_file.display()
        );
    }

    let mut programs: BTreeMap<String, ProgramRaw> = BTreeMap::new();
    for p in file.program {
        let autorestart = p
            .autorestart
            .map(|v| match v {
                toml::Value::Boolean(true) => Some(RestartPolicy::Always),
                toml::Value::Boolean(false) => Some(RestartPolicy::No),
                other => other.as_str().and_then(|s| parse_restart_literal(s).ok()),
            })
            .flatten();
        programs.insert(
            p.name.clone(),
            ProgramRaw {
                action: BTreeMap::new(),
                command: Some(p.command),
                args: p.args,
                desc: None,
                work_dir: p.working_dir.map(PathBuf::from),
                env: p.environment,
                user: None,
                group: None,
                umask: None,
                depends_on: None,
                restart: None,
                autorestart,
                exit_codes: None,
                restart_backoff: p.restart_backoff,
                max_restart_backoff: p.max_restart_backoff,
                max_restarts: p.max_restarts,
                backoff_reset_after: p.backoff_reset_after,
                startsecs: None,
                startretries: None,
                stop_timeout: p.stop_timeout,
                restart_on_unhealthy: None,
                log: None,
                log_max_size: None,
                log_rotate_keep: None,
                health_check: None,
                health_interval: None,
                health_timeout: None,
                health_retries: None,
                health_start_period: None,
                sandbox: None,
            },
        );
    }

    let app_name = dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "legacy-app".to_string());
    let out = AppRaw {
        app: Some(AppMeta {
            desc: Some(format!("imported from {}", legacy_path.display())),
            ..Default::default()
        }),
        program: programs,
    };
    let body = toml::to_string_pretty(&out).context("failed to serialize imported app config")?;
    std::fs::write(
        &new_file,
        format!(
            "# Generated by `ak compose` from a v0.1 config. Source: {}\n\n{}",
            legacy_path.display(),
            body
        ),
    )
    .with_context(|| format!("failed to write {}", new_file.display()))?;

    let daemon_hint: Vec<String> = file
        .daemon
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default();

    Ok(LegacyImport {
        app_name,
        new_file,
        daemon_hint,
    })
}

// ---------------------------------------------------------------------------
// `config` subcommand engine (add-config-subcommand)
// ---------------------------------------------------------------------------

/// A strong-typed `[daemon]` key value after CLI parsing.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyValue {
    Str(String),
    Float(f64),
}

impl std::fmt::Display for KeyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyValue::Str(s) => f.write_str(s),
            KeyValue::Float(v) => f.write_str(&fmt_float(*v)),
        }
    }
}

/// Render a float the way TOML and humans expect it (1.0 keeps its decimal
/// point — a bare `1` would change the field's type on re-read).
fn fmt_float(v: f64) -> String {
    if v.is_finite() && v == v.trunc() && v.abs() < 1e15 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// Type parsers for the known `[daemon]` keys (design D3). Range rules that
/// belong to whole-config validation (e.g. monitor_interval <= 60) are NOT
/// duplicated here — the post-write validation catches them and the write
/// rolls back. `log_buffer_size` is parsed here because its size syntax (and
/// > 0) is the key's own type.
const LOG_LEVELS: [&str; 5] = ["trace", "debug", "info", "warn", "error"];

fn parse_log_level(s: &str) -> std::result::Result<KeyValue, String> {
    if LOG_LEVELS.contains(&s) {
        Ok(KeyValue::Str(s.to_string()))
    } else {
        Err(format!("log_level must be one of {}", LOG_LEVELS.join("|")))
    }
}

/// `daemon.socket`: the endpoint value is validated by the transport layer
/// (same gate the loader applies), so an accepted write can never fail at
/// bind time with a confusing message.
fn parse_socket(s: &str) -> std::result::Result<KeyValue, String> {
    crate::transport::Endpoint::parse(s).map_err(|e| e.to_string())?;
    Ok(KeyValue::Str(s.to_string()))
}

/// `webui.auth_token`: the reserved `auto` (or unconfigured) or a non-empty
/// fixed token. An empty value would read as "console is unauthenticated",
/// which is never what a caller writing the key meant (and no longer exists
/// as a mode).
fn parse_webui_auth_token(s: &str) -> std::result::Result<KeyValue, String> {
    if s.is_empty() {
        return Err("webui.auth_token: must be `auto` or a non-empty string".to_string());
    }
    Ok(KeyValue::Str(s.to_string()))
}

/// `[daemon] auth_token`: non-empty. The credential is the tcp:// control
/// endpoint's only defense, so an empty value is always a mistake — a tcp://
/// socket with one is rejected by the whole-config combination check, and a
/// path-form socket rejects the key entirely (removal is `--delete`'s job,
/// not `--set auth_token=`).
fn parse_daemon_auth_token(s: &str) -> std::result::Result<KeyValue, String> {
    if s.trim().is_empty() {
        return Err("daemon.auth_token: must be a non-empty string".to_string());
    }
    Ok(KeyValue::Str(s.to_string()))
}

fn parse_monitor_interval(s: &str) -> std::result::Result<KeyValue, String> {
    let v: f64 = s
        .parse()
        .map_err(|_| format!("monitor_interval must be a positive number, got {s:?}"))?;
    if v <= 0.0 || !v.is_finite() {
        return Err(format!("monitor_interval must be > 0, got {s:?}"));
    }
    Ok(KeyValue::Float(v))
}

/// `daemon.log_buffer_size`: a size string whose parsed byte value must be
/// > 0; the string itself is stored verbatim (config --get echoes it, the
/// init template renders it) so `"2MB"` round-trips rather than becoming a
/// bare byte count.
fn parse_log_buffer_size_key(s: &str) -> std::result::Result<KeyValue, String> {
    parse_log_buffer_size(s)
        .map(|_| KeyValue::Str(s.to_string()))
        .map_err(|e| format!("{e:#}"))
}

fn parse_string(s: &str) -> std::result::Result<KeyValue, String> {
    Ok(KeyValue::Str(s.to_string()))
}

/// `webui.listen` parser: the same host:port gate the loader applies, so an
/// accepted value can never fail validation after the write.
fn parse_webui_listen(s: &str) -> std::result::Result<KeyValue, String> {
    validate_listen_addr(s).map_err(|e| format!("webui.listen: {e}"))?;
    Ok(KeyValue::Str(s.to_string()))
}

/// `state_dir` parser: non-empty and absolute — the same rule load-time
/// validation applies, so a value `config --set` accepts can never fail the
/// post-write whole-config validation (harden-daemon-autostart 2.2).
fn parse_state_dir(s: &str) -> std::result::Result<KeyValue, String> {
    if s.trim().is_empty() {
        return Err(
            "must not be empty (expected an absolute directory path, e.g. /var/lib/appkeeper)"
                .to_string(),
        );
    }
    if !Path::new(s).is_absolute() {
        return Err(format!(
            "must be an absolute path, got {s:?} (e.g. /var/lib/appkeeper)"
        ));
    }
    Ok(KeyValue::Str(s.to_string()))
}

/// One known config key: a leaf inside a known table. Built-in defaults are
/// NOT copied here — they flow from the settings structs' `Default` impls via
/// the display helpers and the init template (design D3: one source of truth,
/// no drift). `set`/`get`/`delete` all resolve through these tables, so a
/// later change that adds keys extends one list.
pub struct DaemonKey {
    pub name: &'static str,
    pub parse: fn(&str) -> std::result::Result<KeyValue, String>,
}

pub const DAEMON_KEYS: &[DaemonKey] = &[
    DaemonKey {
        name: "log_level",
        parse: parse_log_level,
    },
    DaemonKey {
        name: "log_dir",
        parse: parse_string,
    },
    DaemonKey {
        name: "monitor_interval",
        parse: parse_monitor_interval,
    },
    DaemonKey {
        name: "socket",
        parse: parse_socket,
    },
    DaemonKey {
        name: "auth_token",
        parse: parse_daemon_auth_token,
    },
    DaemonKey {
        name: "log_buffer_size",
        parse: parse_log_buffer_size_key,
    },
    DaemonKey {
        name: "app_dir",
        parse: parse_string,
    },
    DaemonKey {
        name: "state_dir",
        parse: parse_state_dir,
    },
];

pub fn find_daemon_key(name: &str) -> Option<&'static DaemonKey> {
    DAEMON_KEYS.iter().find(|k| k.name == name)
}

/// `[webui]` section keys (config-driven-webui): the section's presence
/// enables the console, so `listen` is the only switch — there is no
/// `enabled` boolean. `auth_token` is the console's own (optional)
/// credential; it has nothing to do with the control plane, which has none.
pub const WEBUI_KEYS: &[DaemonKey] = &[
    DaemonKey {
        name: "listen",
        parse: parse_webui_listen,
    },
    DaemonKey {
        name: "auth_token",
        parse: parse_webui_auth_token,
    },
];

fn find_webui_key(name: &str) -> Option<&'static DaemonKey> {
    WEBUI_KEYS.iter().find(|k| k.name == name)
}

/// Resolve a CLI key to its `(table, leaf)`. Bare names are `[daemon]` leaf
/// shorthand (existing behavior); `daemon.<leaf>` and `webui.<leaf>` name the
/// table directly. Returns `None` for unknown keys.
fn resolve_key(key: &str) -> Option<(&'static str, &str)> {
    if let Some(leaf) = key.strip_prefix("daemon.") {
        return find_daemon_key(leaf).map(|_| ("daemon", leaf));
    }
    if let Some(leaf) = key.strip_prefix("webui.") {
        return find_webui_key(leaf).map(|_| ("webui", leaf));
    }
    find_daemon_key(key).map(|_| ("daemon", key))
}

/// The table a (pre-validated) key addresses — the write path routes on it.
fn resolve_key_table(key: &str) -> Option<&'static str> {
    resolve_key(key).map(|(table, _)| table)
}

/// The leaf of a (pre-validated) dotted or bare key.
fn key_leaf(key: &str) -> &str {
    key.rsplit_once('.').map(|(_, leaf)| leaf).unwrap_or(key)
}

fn known_key_list() -> String {
    let mut names: Vec<String> = DAEMON_KEYS.iter().map(|k| k.name.to_string()).collect();
    names.extend(WEBUI_KEYS.iter().map(|k| format!("webui.{}", k.name)));
    names.join(", ")
}

/// A removed `[daemon]` key named by a `config` invocation, so `--set
/// port=1` says "use socket" instead of "unknown key" (D7).
fn removed_key_hint(key: &str) -> Option<String> {
    let leaf = key.strip_prefix("daemon.").unwrap_or(key);
    REMOVED_DAEMON_KEYS
        .contains(&leaf)
        .then(|| removed_key_error(leaf))
}

/// The "this key is gone" message a `config` command should print, or the
/// generic unknown-key message when the key is simply wrong.
fn unknown_key_message(key: &str) -> String {
    match removed_key_hint(key) {
        Some(hint) => hint,
        None => format!(
            "unknown config key {key:?} (known keys: {})",
            known_key_list()
        ),
    }
}

/// Display one `[daemon]` field for `--get`. Reads the typed field off the
/// settings struct, so a file value and the built-in default render the same
/// way (the default flows from `DaemonSettings::default`, never a literal).
pub fn daemon_key_display(settings: &DaemonSettings, name: &str) -> String {
    match name {
        "log_level" => settings.log_level.clone(),
        "log_dir" => settings.log_dir.to_string_lossy().into_owned(),
        "monitor_interval" => fmt_float(settings.monitor_interval),
        "socket" => settings.socket.to_string_lossy().into_owned(),
        // Unconfigured prints the empty string (spec: --get auth_token 未配置
        // 打印空串) — the key has no default to fall back to.
        "auth_token" => settings.auth_token.clone().unwrap_or_default(),
        "log_buffer_size" => settings.log_buffer_size.clone(),
        "app_dir" => settings.app_dir.to_string_lossy().into_owned(),
        // Unconfigured prints the derived platform State default for THIS
        // process environment (spec: 服务形态的实际取值由 systemd 注入，可能与
        // CLI 打印结果不同 — the unit's StateDirectory reaches the daemon via
        // STATE_DIRECTORY, which a CLI `--get` cannot see).
        "state_dir" => {
            resolve_state_dir(&StateDirEnv::capture(settings.state_dir.as_deref(), false))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        }
        // Callers resolve names through DAEMON_KEYS first.
        _ => unreachable!("key table and display are in sync: {name:?}"),
    }
}

/// `[webui]` field for `--get`; an absent section answers with the built-in
/// default listen, and an unconfigured token answers with the reserved
/// effective value `auto` (design D9 — same shape as `listen`'s default).
pub fn webui_key_display(settings: Option<&WebuiSettings>, name: &str) -> String {
    match name {
        "listen" => settings
            .map(|w| w.listen.clone())
            .unwrap_or_else(|| DEFAULT_WEBUI_LISTEN.to_string()),
        "auth_token" => settings
            .and_then(|w| w.auth_token.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| WebuiTokenMode::Auto.as_str().to_string()),
        other => unreachable!("webui key table and display are in sync: {other:?}"),
    }
}

/// `config --get` effective value: a missing file answers with the built-in
/// defaults (same semantics as the daemon's `load_or_default`); a present
/// file must be valid, and its typed value wins over the default. A missing
/// `[webui]` section answers with the built-in default listen too (the
/// section is presence-based; the key itself keeps a default).
pub fn config_effective_value(text: Option<&str>, name: &str) -> Result<String> {
    let Some((table, leaf)) = resolve_key(name) else {
        bail!("{}", unknown_key_message(name));
    };
    let cfg = match text {
        None => DaemonConfig::empty(),
        Some(t) => {
            let cfg: DaemonConfig =
                toml::from_str(t).with_context(|| "daemon config is invalid".to_string())?;
            cfg.validate()
                .with_context(|| "daemon config is invalid".to_string())?;
            cfg
        }
    };
    Ok(match table {
        "daemon" => daemon_key_display(&cfg.daemon, leaf),
        "webui" => webui_key_display(cfg.webui.as_ref(), leaf),
        other => unreachable!("key tables are daemon|webui: {other:?}"),
    })
}

/// Parse `--set K=V` pairs against the key whitelist. Every pair is validated
/// before anything is written (all-or-nothing; spec: 不落盘 on rejection).
pub fn parse_sets(pairs: &[String]) -> Result<Vec<(String, KeyValue)>> {
    let mut out = Vec::new();
    for p in pairs {
        let (k, v) = p
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("--set expects KEY=VALUE, got {p:?}"))?;
        let key =
            resolve_key_table(k).ok_or_else(|| anyhow::anyhow!("{}", unknown_key_message(k)))?;
        let leaf = key_leaf(k);
        // The leaf parser is the strong-typed gate (resolve_key validated the
        // table membership; this validates the value).
        let kv = match key {
            "daemon" => (find_daemon_key(leaf).expect("resolve_key validated").parse)(v),
            "webui" => (find_webui_key(leaf).expect("resolve_key validated").parse)(v),
            other => unreachable!("key tables are daemon|webui: {other:?}"),
        }
        .map_err(|e| anyhow::anyhow!("--set {p}: {e}"))?;
        out.push((k.to_string(), kv));
    }
    Ok(out)
}

/// The old value's decor (whitespace after `=` / same-line trailing comment),
/// re-attached to the new value so the line keeps its exact spacing and
/// comments. Comments above the key live on the key node and survive the
/// replacement untouched.
type ValueDecor = (Option<toml_edit::RawString>, Option<toml_edit::RawString>);

fn table_value_decor(tbl: &toml_edit::Table, key: &str) -> ValueDecor {
    tbl.get(key)
        .and_then(|it| it.as_value())
        .map(|v| (v.decor().prefix().cloned(), v.decor().suffix().cloned()))
        .unwrap_or((None, None))
}

fn inline_value_decor(tbl: &toml_edit::InlineTable, key: &str) -> ValueDecor {
    tbl.get(key)
        .map(|v| (v.decor().prefix().cloned(), v.decor().suffix().cloned()))
        .unwrap_or((None, None))
}

/// Build a toml_edit value item carrying the old line's decor.
fn typed_value_item(kv: &KeyValue, decor: ValueDecor) -> toml_edit::Item {
    let mut item = match kv {
        KeyValue::Str(s) => toml_edit::value(s.clone()),
        KeyValue::Float(f) => toml_edit::value(*f),
    };
    if let Some(v) = item.as_value_mut() {
        if let Some(pfx) = decor.0 {
            v.decor_mut().set_prefix(pfx);
        }
        if let Some(sfx) = decor.1 {
            v.decor_mut().set_suffix(sfx);
        }
    }
    item
}

/// Replace one value in a `[daemon]` table. Assignment through `IndexMut`
/// swaps only the value node — the key keeps its own decor (comments above
/// the line, spacing). `Table::insert` would reformat the key and is avoided.
fn set_value_in_table(tbl: &mut toml_edit::Table, key: &str, kv: &KeyValue) {
    let decor = table_value_decor(tbl, key);
    let item = typed_value_item(kv, decor);
    tbl[key] = item;
}

/// Same for the dotted-key style (`daemon.port = 1` parses as an inline table).
fn set_value_in_inline(tbl: &mut toml_edit::InlineTable, key: &str, kv: &KeyValue) {
    let decor = inline_value_decor(tbl, key);
    let item = typed_value_item(kv, decor);
    // typed_value_item always builds Item::Value, so this cannot fail.
    let value = match item.into_value() {
        Ok(v) => v,
        Err(_) => unreachable!("typed_value_item builds Item::Value"),
    };
    match tbl.get_mut(key) {
        Some(slot) => *slot = value,
        None => {
            tbl.insert(key, value);
        }
    }
}

/// Parse+validate daemon config text (the base of a write must be legal —
/// design D2: only touch valid files).
fn load_daemon_text(text: &str) -> Result<DaemonConfig> {
    let cfg: DaemonConfig =
        toml::from_str(text).with_context(|| "existing daemon config is invalid".to_string())?;
    cfg.validate()
        .with_context(|| "existing daemon config is invalid".to_string())?;
    Ok(cfg)
}

/// `config --set`: read-modify-write via toml_edit — only the target value
/// nodes change; untouched keys keep their order, formatting and comments.
/// Keys route to their table (`[daemon]` leaves, `webui.listen` → `[webui]`);
/// setting a `[webui]` key creates the section when missing (that is how
/// `--set webui.listen=...` turns the console on). The rendered text is
/// validated as a whole before it is returned; the caller writes it
/// atomically (design D2/D4).
pub fn config_apply_sets(text: &str, sets: &[(String, KeyValue)]) -> Result<String> {
    load_daemon_text(text)?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| "failed to parse daemon config as TOML".to_string())?;
    for (key, kv) in sets {
        let table = resolve_key_table(key).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown config key {key:?} (known keys: {})",
                known_key_list()
            )
        })?;
        let leaf = key_leaf(key);
        let item = doc
            .entry(table)
            .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
        match item {
            toml_edit::Item::Table(t) => set_value_in_table(t, leaf, kv),
            toml_edit::Item::Value(toml_edit::Value::InlineTable(t)) => {
                set_value_in_inline(t, leaf, kv)
            }
            _ => bail!("[{table}] entry is not a table — cannot set {key:?}"),
        }
    }
    let rendered = doc.to_string();
    let out: DaemonConfig = toml::from_str(&rendered)
        .with_context(|| "the new config does not validate".to_string())?;
    out.validate()
        .with_context(|| "the new config does not validate".to_string())?;
    Ok(rendered)
}

/// `config --delete` result: `Changed` carries the re-rendered text; `NoChange`
/// means no target existed (file untouched, idempotent success).
#[derive(Debug, PartialEq)]
pub enum DeleteOutcome {
    Changed(String),
    NoChange,
}

/// One resolved `--delete` target: a leaf key inside a known table, or a
/// whole optional table. Bare keys are shorthand for `[daemon]` leaves
/// (`port` ≡ `daemon.port`); the presence-based `[webui]` section is deleted
/// as a whole with its bare table name (`--delete webui` = console off).
#[derive(Debug, PartialEq)]
enum DeleteTarget {
    Leaf(&'static str, String),
    Table(&'static str),
}

fn resolve_delete_target(path: &str) -> std::result::Result<DeleteTarget, String> {
    // A removed key is reported before the generic unknown-key branches, so
    // `--delete port` explains itself instead of listing the whitelist.
    if let Some(hint) = removed_key_hint(path) {
        return Err(hint);
    }
    match path.split_once('.') {
        None => {
            if find_daemon_key(path).is_some() {
                Ok(DeleteTarget::Leaf("daemon", path.to_string()))
            } else if path == "webui" {
                Ok(DeleteTarget::Table("webui"))
            } else {
                Err(format!(
                    "unknown config key {path:?} (known keys: {}; a bare optional table name \
                     deletes the whole section, e.g. --delete webui)",
                    known_key_list()
                ))
            }
        }
        Some((table, leaf)) => match table {
            "daemon" => {
                if find_daemon_key(leaf).is_some() {
                    Ok(DeleteTarget::Leaf("daemon", leaf.to_string()))
                } else {
                    Err(format!(
                        "unknown [daemon] key {path:?} (known keys: {})",
                        known_key_list()
                    ))
                }
            }
            "webui" => {
                if find_webui_key(leaf).is_some() {
                    Ok(DeleteTarget::Leaf("webui", leaf.to_string()))
                } else {
                    Err(format!(
                        "unknown [webui] key {path:?} (known keys: {}; delete the whole \
                         section with `--delete webui`)",
                        known_key_list()
                    ))
                }
            }
            other => Err(format!(
                "unknown table {other:?} in delete path {path:?} — the config key table covers \
                 [daemon] leaves and the [webui] section"
            )),
        },
    }
}

/// `config --delete`: resolve every target first (all-or-nothing), then remove
/// the value nodes via toml_edit. Absent targets are skipped; when nothing
/// was removed the original text is returned untouched as `NoChange`.
/// Deletion puts a key back into its "unconfigured" state (built-in defaults
/// apply again); deleting the `[webui]` table switches the console off.
/// Rendered output is validated like `--set`.
pub fn config_apply_deletes(text: &str, targets: &[String]) -> Result<DeleteOutcome> {
    load_daemon_text(text)?;
    let mut resolved = Vec::new();
    for t in targets {
        resolved.push(resolve_delete_target(t).map_err(|e| anyhow::anyhow!("{e}"))?);
    }
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| "failed to parse daemon config as TOML".to_string())?;
    let mut any = false;
    for target in &resolved {
        match target {
            DeleteTarget::Leaf(table, leaf) => match doc.get_mut(*table) {
                Some(toml_edit::Item::Table(tbl)) if tbl.contains_key(leaf.as_str()) => {
                    tbl.remove(leaf.as_str());
                    any = true;
                }
                // Dotted-key style config: `daemon.port = 1` parses as an
                // inline table.
                Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(tbl)))
                    if tbl.contains_key(leaf.as_str()) =>
                {
                    tbl.remove(leaf.as_str());
                    any = true;
                }
                // Table present without the leaf, or not present at all: the
                // target is absent.
                _ => {}
            },
            DeleteTarget::Table(table) => {
                // Covers both the `[webui]` table style and the dotted-key
                // style (a root `webui` key holding an inline table).
                if doc.remove(*table).is_some() {
                    any = true;
                }
            }
        }
    }
    if !any {
        return Ok(DeleteOutcome::NoChange);
    }
    let rendered = doc.to_string();
    let out: DaemonConfig = toml::from_str(&rendered)
        .with_context(|| "the new config does not validate".to_string())?;
    out.validate()
        .with_context(|| "the new config does not validate".to_string())?;
    Ok(DeleteOutcome::Changed(rendered))
}

/// Write a rendered daemon config atomically with a post-write validation
/// gate (design D4): temp file next to the target → load+validate the temp
/// content → rename over the target. Validation failure removes the temp
/// file and leaves the target untouched; a crash never leaves a half-written
/// config behind.
pub fn atomic_write_daemon_config(path: &Path, text: &str) -> Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "daemon.toml".to_string());
    let tmp = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join(format!("{name}.tmp"));
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    if let Err(e) = DaemonConfig::load_or_default(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow::anyhow!("{e:#}")).context(format!(
            "rejected: the new config does not validate; {} was not modified",
            path.display()
        ));
    }
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

/// The fully commented `[app-default]` template section of the init output.
const INIT_APP_DEFAULT_SECTION: &str = "\
# ---------------------------------------------------------------------------
# Shared defaults for every app ([app-default]) — optional, but the line below
# keeps the out-of-the-box supervised experience (crash restart + daemon-start
# pull-up). Priority: [program.*] explicit fields > the app file's [app] table
# > this. Field names match program-level fields:
[app-default]
# Startup/restart policy: no | on-failure | always | unless-stopped.
# Unset at every layer means the built-in default `no` (nothing is pulled up
# or restarted) — docker-aligned; this template opts in explicitly.
restart = \"always\"
# restart_backoff = 1.0
# max_restart_backoff = 30.0
# max_restarts = 0
";

/// Render the `config --init` daemon template: `[daemon]` with every known
/// key at its built-in default (injected from [`DaemonSettings::default`],
/// design D3/D5) plus a fully commented `[app-default]` template section.
pub fn render_init_template() -> String {
    let d = DaemonSettings::default();
    // Strings render through toml_edit so escaping is always valid TOML.
    let s = |v: &str| toml_edit::Value::from(v.to_string()).to_string();
    let mut out = format!(
        "\
# appkeeper daemon config — generated by `ak config --init`.
#
# Every field below is the built-in default; edit freely, or delete the file
# entirely (a missing config means \"run with defaults\").
# The embedded web console is opt-in and stays OFF by default: add a
# `[webui]` section (optionally with `listen = \"127.0.0.1:9877\"`) to enable
# it, or run `ak config --set webui.listen=127.0.0.1:9877` + reload.
# Validate:  ak validate          Edit:  ak config --edit
# Scripted:  ak config --get socket | --set socket=/tmp/ak.sock | --delete socket

[daemon]
# Daemon log level: trace | debug | info | warn | error.
log_level = {log_level}
# Directory for child process stdout/stderr logs; must be an absolute path.
# /tmp (%TEMP% on Windows) is volatile — pin an absolute path such as
# /var/log/appkeeper for logs that survive reboots. LOGS ONLY: the persistent
# user-stop state lives in state_dir below, so this directory can be cleared
# or rotated at any time.
log_dir = {log_dir}
# Persistent state directory — holds the `unless-stopped` user-stop records
# and must survive reboots. Independent of log_dir (rotating or clearing the
# logs never touches the records); must be an absolute path. Unset = derived:
# under systemd the unit's StateDirectory is injected via $STATE_DIRECTORY
# (/var/lib/appkeeper/<uid> for the `daemon install` unit); otherwise the
# platform State default (/var/lib/appkeeper/<uid> for root,
# $XDG_STATE_HOME/appkeeper or ~/.local/state/appkeeper on unix,
# %ProgramData%/appkeeper/state for the Windows service). Pin it explicitly
# when running outside systemd without a unit-provided StateDirectory.
# state_dir = \"/var/lib/appkeeper/state\"
# Service form (`daemon install`) note: the daemon does NOT inherit the login
# shell's environment — the unit pins a deterministic PATH, and programs that
# need HOME or similar must declare them in the app config's `env`.
# Supervision loop period in seconds, range (0, 60].
monitor_interval = {monitor_interval}
# Control endpoint (URL, shape by scheme): the default below is a local IPC
# socket (a named pipe on Windows); a `tcp://host:port` value turns it into
# a TCP control endpoint instead. HTTP/1.1 rides on either form; the CLI,
# `ak shell` and appkeeper-bench all talk here. On the IPC form WHO may
# connect is decided by the OPERATING SYSTEM (socket mode 0600 in a 0700
# per-uid directory; a DACL on Windows). The default is per-uid, so root and
# a normal user can each run their own daemon without colliding.
socket = {socket}
# Bearer credential for the control endpoint — ONLY for the tcp:// form:
# uncomment it together with `socket = \"tcp://host:port\"`. On a tcp://
# endpoint the token is required (the network can reach it; the token is its
# only defense — plaintext HTTP, so keep it inside a trusted network or an
# SSH tunnel). On the default path form this key must stay commented out:
# setting auth_token on a local IPC endpoint is a validation error.
# auth_token = \"change-me\"
# In-memory log buffer budget per program, stdout+stderr combined (the source
# for `ak log` and the webui live log). Size string: KB/MB/GB (1024 steps) or
# plain bytes; must be > 0. Per-program override: [program.<name>.log]
# buffer_size = 1MB. Oldest whole lines are evicted when over budget;
# a single line longer than the budget keeps only its leading UTF-8 prefix.
log_buffer_size = {log_buffer_size}
# App registry directory: one <name>.toml record per registered app.
# A relative value resolves against the directory of THIS config file.
app_dir = {app_dir}

",
        log_level = s(&d.log_level),
        log_dir = s(&d.log_dir.to_string_lossy()),
        monitor_interval = fmt_float(d.monitor_interval),
        socket = s(&d.socket.to_string_lossy()),
        log_buffer_size = s(&d.log_buffer_size),
        app_dir = s(&d.app_dir.to_string_lossy()),
    );
    out.push_str(INIT_APP_DEFAULT_SECTION);
    out
}

/// The all-commented app config template written as
/// `<app_dir>/example.toml.sample` by `config --init`. The `.sample` suffix
/// keeps it out of the registry scan (only `.toml` records are discovered).
pub const APP_EXAMPLE_SAMPLE: &str = "\
# example.toml.sample — an annotated APP config template (not loaded by
# appkeeper; the .sample suffix keeps it out of the registry scan).
#
# Usage: copy it into your app deployment directory as `appkeeper.toml`, set
# `command`, then run `ak compose .` in that directory.
# Priority: [program.*] explicit fields > the [app] table > [app-default].
#
# [app]
# name = \"myapp\"               # app name; must equal the record file name (myapp.toml)
# desc = \"An example app.\"     # display text (shown in `ak ps` and the console)
# restart = \"always\"          # no | on-failure | always | unless-stopped
#
# [program.main]
# command = \"/opt/myapp/myserver --port 8080\"   # single line, shell-lexed
# desc = \"The main server process\"            # optional program-level display text
# work_dir = \".\"
# env = { LOG = \"info\" }
# depends_on = []
# health_check = \"http://127.0.0.1:8080/health\"  # http(s):// | tcp:// | exec
";

/// What `config --init` created (for the caller's report).
#[derive(Debug)]
pub struct InitReport {
    pub config_file: PathBuf,
    pub app_dir: PathBuf,
    pub sample_file: PathBuf,
    pub sample_created: bool,
}

/// `config --init`: render the daemon template at `config_path`, create the
/// app registry directory (the rendered `app_dir` resolved against the config
/// file's directory — same rule the supervisor uses) and write the commented
/// `example.toml.sample` into it (skipped when it already exists, design D5).
/// The caller refuses to run this when the config file already exists.
pub fn config_init(config_path: &Path) -> Result<InitReport> {
    let text = render_init_template();
    if let Some(dir) = config_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create config dir {}", dir.display()))?;
    }
    std::fs::write(config_path, &text)
        .with_context(|| format!("cannot write {}", config_path.display()))?;

    let config_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let app_dir = resolve_path(&DaemonSettings::default().app_dir, config_dir);
    std::fs::create_dir_all(&app_dir)
        .with_context(|| format!("cannot create app dir {}", app_dir.display()))?;
    let sample = app_dir.join("example.toml.sample");
    let sample_created = !sample.exists();
    if sample_created {
        std::fs::write(&sample, APP_EXAMPLE_SAMPLE)
            .with_context(|| format!("cannot write {}", sample.display()))?;
    }
    Ok(InitReport {
        config_file: config_path.to_path_buf(),
        app_dir,
        sample_file: sample,
        sample_created,
    })
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_command_lines() {
        assert_eq!(
            split_command("python -m http.server 8000"),
            vec!["python", "-m", "http.server", "8000"]
        );
        assert_eq!(split_command("echo \"a b\" c"), vec!["echo", "a b", "c"]);
        assert_eq!(split_command("  spaced   out  "), vec!["spaced", "out"]);
    }

    /// configuration: identifiers are [A-Za-z0-9_-]+ — dots, spaces and
    /// non-ASCII are rejected (breaking tighten, glossary 标识符不变量).
    #[test]
    fn name_charset_is_strict() {
        for ok in ["api", "web-1", "worker_2", "A-b_c9"] {
            assert!(is_valid_name(ok), "{ok:?} must pass");
        }
        for bad in [
            "",           // empty
            "my.web",     // dot (composite names are not identifiers)
            "my web",     // space
            "プログラム", // non-ASCII
            "a/b",        // path separator
            "..",         // dot-dot (dots are illegal anyway)
            "a\nb",       // control char
        ] {
            assert!(!is_valid_name(bad), "{bad:?} must be rejected");
        }
        // The gate rejects at resolve time with a repair hint.
        let r = app_of("[program.\"my.web\"]\ncommand = 'x'\n");
        let msg = r.err().unwrap().to_string();
        assert!(
            msg.contains("my.web") && msg.contains("[A-Za-z0-9_-]"),
            "{msg}"
        );
        let app_err = resolve_app(
            "bad name",
            Path::new("x.toml"),
            &toml::from_str("[program.a]\ncommand='x'\n").unwrap(),
            None,
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            app_err.contains("bad name") && app_err.contains("invalid"),
            "{app_err}"
        );
    }

    /// configuration: the minimal action table resolves; timeout defaults to
    /// 30 and explicit positive values pass through.
    #[test]
    fn action_table_minimal_and_timeout() {
        let a = app_of(
            "[program.api]\ncommand = 'x'\n\n[program.api.action.flush]\ncommand = 'curl -fsS http://h/flush'\n",
        )
        .unwrap();
        let act = a.programs[0].actions.get("flush").expect("flush resolved");
        assert_eq!(act.command, "curl -fsS http://h/flush");
        assert_eq!(act.timeout, 30, "omitted timeout defaults to 30");
        let b = app_of(
            "[program.api]\ncommand = 'x'\n\n[program.api.action.flush]\ncommand = 'x'\ntimeout = 5\n",
        )
        .unwrap();
        assert_eq!(b.programs[0].actions["flush"].timeout, 5);
    }

    /// configuration: action definitions are validated — timeout range,
    /// empty command, unknown fields, reserved words, bad names.
    #[test]
    fn action_table_validation() {
        // timeout = 0 is rejected and names the field.
        let r = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.t0]\ncommand='x'\ntimeout = 0\n",
        );
        let msg = r.err().unwrap().to_string();
        assert!(msg.contains("timeout") && msg.contains("> 0"), "{msg}");
        // A negative timeout fails at TOML parse time and names the field.
        let r = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.tn]\ncommand='x'\ntimeout = -1\n",
        );
        let msg = r.err().unwrap().to_string();
        assert!(
            msg.contains("timeout"),
            "parse error must name the field: {msg}"
        );
        // Unknown fields inside an action table are rejected.
        assert!(
            app_of(
                "[program.api]\ncommand='x'\n\n[program.api.action.u]\ncommand='x'\nretries = 3\n"
            )
            .is_err()
        );
        // Empty / whitespace-only command.
        let msg = app_of("[program.api]\ncommand='x'\n\n[program.api.action.e]\ncommand = ' '\n")
            .err()
            .unwrap()
            .to_string();
        assert!(msg.contains("command must not be empty"), "{msg}");
        // Built-in action names are reserved.
        for reserved in RESERVED_ACTIONS {
            let msg = app_of(&format!(
                "[program.api]\ncommand='x'\n\n[program.api.action.{reserved}]\ncommand='x'\n"
            ))
            .err()
            .unwrap()
            .to_string();
            assert!(
                msg.contains("reserved") && msg.contains(reserved),
                "{reserved} must be rejected: {msg}"
            );
        }
        // Observe-only commands and `apply` are NOT reserved (glossary).
        assert!(
            app_of("[program.api]\ncommand='x'\n\n[program.api.action.status]\ncommand='x'\n")
                .is_ok()
        );
        assert!(
            app_of("[program.api]\ncommand='x'\n\n[program.api.action.apply]\ncommand='x'\n")
                .is_ok()
        );
        // Action names follow the same identifier charset.
        let msg = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.\"bad.name\"]\ncommand='x'\n",
        )
        .err()
        .unwrap()
        .to_string();
        assert!(msg.contains("bad.name") && msg.contains("invalid"), "{msg}");
    }

    /// configuration: variable names in action commands are checked at
    /// resolve time; unknown-domain `${...}` stays untouched for the shell;
    /// multi-line commands pass validation.
    #[test]
    fn action_variables_validated_and_multiline_ok() {
        // Unknown program field rejected, error names the variable.
        let msg = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.f]\ncommand = 'curl http://h/?pid=${program.api.hello}'\n",
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            msg.contains("unknown action variable") && msg.contains("program.api.hello"),
            "{msg}"
        );
        // Unknown daemon field rejected.
        assert!(app_of("[program.api]\ncommand='x'\n\n[program.api.action.d]\ncommand = 'x ${daemon.wat}'\n").is_err());
        // Incomplete known-domain references rejected.
        assert!(
            app_of(
                "[program.api]\ncommand='x'\n\n[program.api.action.i]\ncommand = 'x ${program}'\n"
            )
            .is_err()
        );
        assert!(app_of("[program.api]\ncommand='x'\n\n[program.api.action.i2]\ncommand = 'x ${program.api}'\n").is_err());
        // All documented variables validate.
        let ok = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.v]\ncommand = '''x ${program.api.pid} ${program.api.state} ${program.api.app} ${program.api.work_dir} ${program.api.log_dir} ${app.api.path} ${daemon.pid} ${daemon.socket} ${daemon.log_dir} ${daemon.app_dir}'''",
        );
        assert!(ok.is_ok(), "documented variables must validate: {ok:?}");
        // Shell-domain variables are not appkeeper's business.
        assert!(app_of("[program.api]\ncommand='x'\n\n[program.api.action.h]\ncommand = 'echo ${HOME} ${foo.bar}'\n").is_ok());
        // Multi-line command (TOML literal string) validates.
        let multi = app_of(
            "[program.api]\ncommand='x'\n\n[program.api.action.m]\ncommand = '''\necho one\necho two\n'''",
        );
        assert!(multi.is_ok(), "multi-line command must validate: {multi:?}");
        // Unterminated ${ stays verbatim (shell's business).
        assert!(substitute_vars("echo ${oops", |_| Some("X".into())) == "echo ${oops");
    }

    /// configuration: spawn-time substitution replaces known-domain variables
    /// with runtime values; a pid that is absent becomes the empty string;
    /// unknown-domain text survives for the shell.
    #[test]
    fn variable_substitution_and_empty_pid() {
        let resolve = |r: &VarRef| -> Option<String> {
            match (r.domain, r.name.as_str(), r.field.as_str()) {
                (VarDomain::Program, "api", "pid") => Some("4242".into()),
                (VarDomain::Program, "api", "state") => Some("running".into()),
                (VarDomain::Program, "api", "work_dir") => Some("/opt/api".into()),
                (VarDomain::Program, "down", "pid") => None, // not running
                (VarDomain::App, "api", "path") => Some("/opt/api/appkeeper.toml".into()),
                (VarDomain::Daemon, _, "socket") => Some("/run/appkeeper/0/ak.sock".into()),
                _ => None,
            }
        };
        assert_eq!(
            substitute_vars(
                "curl --unix-socket ${daemon.socket} http://localhost/v1/status?pid=${program.api.pid}",
                resolve
            ),
            "curl --unix-socket /run/appkeeper/0/ak.sock http://localhost/v1/status?pid=4242"
        );
        // pid of a stopped program: empty string, observable in the command.
        assert_eq!(
            substitute_vars("echo stopped=[${program.down.pid}]", resolve),
            "echo stopped=[]"
        );
        // Shell variables pass through untouched.
        assert_eq!(
            substitute_vars("echo ${HOME} and ${program.api.state} and $USER", resolve),
            "echo ${HOME} and running and $USER"
        );
        // Several references in one command.
        assert_eq!(
            substitute_vars("${program.api.work_dir}:${app.api.path}", resolve),
            "/opt/api:/opt/api/appkeeper.toml"
        );
    }

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("10MB").unwrap(), 10 * 1024 * 1024);
        assert_eq!(parse_size("1GB").unwrap(), 1024u64.pow(3));
        assert_eq!(parse_size("512KB").unwrap(), 512 * 1024);
        assert_eq!(parse_size("4096").unwrap(), 4096);
        assert!(parse_size("abc").is_err());
    }

    fn app_of(toml_text: &str) -> Result<ResolvedApp> {
        let raw: AppRaw = toml::from_str(toml_text)?;
        resolve_app("demo", Path::new("/opt/demo/appkeeper.toml"), &raw, None)
    }

    // -- sandbox (add-process-sandbox 1.1–1.3) ------------------------------

    /// A fresh canonical temp directory for the file-rule tests.
    #[cfg(target_os = "linux")]
    fn sandbox_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ak-sandbox-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    #[cfg(target_os = "linux")]
    fn sandbox_of(toml_text: &str) -> Option<SandboxSpec> {
        app_of(toml_text).unwrap().programs[0].sandbox.clone()
    }

    #[cfg(target_os = "linux")]
    fn sandbox_err(toml_text: &str) -> String {
        app_of(toml_text).unwrap_err().to_string()
    }

    fn program_with_sandbox(body: &str) -> String {
        format!("[program.a]\ncommand = 'x'\n{body}")
    }

    /// 1.1: omitted / `{}` / one field / `file = []` are four distinct
    /// resolved states, and each changes the definition hash.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_states_are_distinct_and_hashed() {
        assert!(sandbox_of(&program_with_sandbox("")).is_none());

        let empty = sandbox_of(&program_with_sandbox("sandbox = {}\n")).unwrap();
        assert_eq!(
            empty,
            SandboxSpec {
                cpu: None,
                mem: None,
                file: None,
            },
            "empty table requests no restriction"
        );
        assert_eq!(empty.file, None, "omitted file is unrestricted, not empty");

        let cpu = sandbox_of(&program_with_sandbox("sandbox = { cpu = 2 }\n")).unwrap();
        assert_eq!(
            cpu,
            SandboxSpec {
                cpu: Some(2.0),
                mem: None,
                file: None,
            }
        );

        let file_empty = sandbox_of(&program_with_sandbox("sandbox = { file = [] }\n")).unwrap();
        assert_eq!(file_empty.file, Some(vec![]), "explicit empty whitelist");
        assert_ne!(
            file_empty,
            SandboxSpec {
                cpu: None,
                mem: None,
                file: None,
            },
            "`file = []` is not an empty sandbox"
        );

        let hashes = [
            app_of(&program_with_sandbox("")).unwrap().programs[0].hash,
            app_of(&program_with_sandbox("sandbox = {}\n"))
                .unwrap()
                .programs[0]
                .hash,
            app_of(&program_with_sandbox("sandbox = { cpu = 2 }\n"))
                .unwrap()
                .programs[0]
                .hash,
            app_of(&program_with_sandbox("sandbox = { file = [] }\n"))
                .unwrap()
                .programs[0]
                .hash,
        ];
        for (i, a) in hashes.iter().enumerate() {
            for b in &hashes[i + 1..] {
                assert_ne!(a, b, "each sandbox state must change the definition hash");
            }
        }
    }

    /// 1.2: the inline table and the `[program.a.sandbox]` section are
    /// equivalent; mixing both forms in one program is a TOML error.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_inline_and_section_forms_are_equivalent() {
        let inline = app_of(&program_with_sandbox(
            "sandbox = { cpu = 2, mem = \"100MB\" }\n",
        ))
        .unwrap();
        let section = app_of(&format!(
            "{}[program.a.sandbox]\ncpu = 2\nmem = \"100MB\"\n",
            program_with_sandbox("")
        ))
        .unwrap();
        assert_eq!(inline.programs[0].sandbox, section.programs[0].sandbox);
        assert_eq!(inline.programs[0].hash, section.programs[0].hash);

        let both = app_of(&program_with_sandbox(
            "sandbox = { cpu = 2 }\n[program.a.sandbox]\nmem = \"1MB\"\n",
        ))
        .unwrap_err()
        .to_string();
        assert!(both.contains("duplicate"), "{both}");
    }

    /// 1.2: `cpu` must be a finite positive number; fractions are allowed.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_cpu_rejects_zero_negative_and_non_finite() {
        for bad in ["0", "-1", "-0.5", "nan", "inf", "-inf"] {
            let e = sandbox_err(&program_with_sandbox(&format!(
                "sandbox = {{ cpu = {bad} }}\n"
            )));
            assert!(e.contains("cpu"), "{bad}: {e}");
        }
        let e = sandbox_err(&program_with_sandbox("sandbox = { cpu = \"2\" }\n"));
        assert!(e.contains("cpu"), "{e}");
        let e = sandbox_err(&program_with_sandbox("sandbox = { cpu = [1] }\n"));
        assert!(e.contains("cpu"), "{e}");

        let half = sandbox_of(&program_with_sandbox("sandbox = { cpu = 0.5 }\n")).unwrap();
        assert_eq!(half.cpu, Some(0.5));
    }

    /// 1.2: `mem` accepts byte integers and the existing 1024-based size
    /// strings; zero, negatives, fractions and bad units are rejected.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_mem_parses_sizes_and_rejects_invalid_values() {
        let mem = |value: &str| {
            sandbox_of(&program_with_sandbox(&format!(
                "sandbox = {{ mem = {value} }}\n"
            )))
            .unwrap()
            .mem
        };
        assert_eq!(mem("\"100MB\""), Some(100 * 1024 * 1024));
        assert_eq!(mem("\"1GB\""), Some(1024u64.pow(3)));
        assert_eq!(mem("\"512KB\""), Some(512 * 1024));
        assert_eq!(mem("4096"), Some(4096));

        for bad in [
            "0",
            "-1",
            "\"0\"",
            "\"0MB\"",
            "\"-1MB\"",
            "\"1.5GB\"",
            "\"abc\"",
            "1.5",
            "true",
        ] {
            let e = sandbox_err(&program_with_sandbox(&format!(
                "sandbox = {{ mem = {bad} }}\n"
            )));
            assert!(e.contains("mem"), "{bad}: {e}");
        }
    }

    /// 1.2: unknown sandbox fields are rejected, and the table is refused on
    /// the `[app]` / `[app-default]` default layers.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_rejects_unknown_fields_and_default_layers() {
        for field in ["network = []", "filesystem = []", "cpus = 2", "deny = []"] {
            let e = sandbox_err(&program_with_sandbox(&format!("sandbox = {{ {field} }}\n")));
            assert!(e.contains("unknown field"), "{field}: {e}");
        }

        let e = app_of("[app]\nsandbox = { cpu = 1 }\n[program.a]\ncommand = 'x'\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("only supported on [program.*]"), "{e}");

        for value in ["{}", "{ cpu = 1 }"] {
            let mut cfg = DaemonConfig::empty();
            let raw: AppDefaults = toml::from_str(&format!("sandbox = {value}\n")).unwrap();
            cfg.app_default = Some(raw);
            let e = cfg.validate().unwrap_err().to_string();
            assert!(e.contains("[app-default]"), "{value}: {e}");
            assert!(e.contains("only supported on [program.*]"), "{value}: {e}");
        }
    }

    /// 1.3: file rules require an existing absolute directory with `:r` /
    /// `:rw`; duplicates merge to `rw` regardless of order.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_file_rules_validate_and_merge() {
        let root = sandbox_dir("file");
        let ro = root.join("ro");
        let rw = root.join("rw");
        let nested = root.join("nested");
        for d in [&ro, &rw, &nested] {
            std::fs::create_dir_all(d).unwrap();
        }
        let plain = root.join("plain.txt");
        std::fs::write(&plain, b"x").unwrap();

        let p = |path: &Path| path.display().to_string();
        let rules = |body: &str| {
            sandbox_of(&program_with_sandbox(&format!(
                "sandbox = {{ file = [{body}] }}\n"
            )))
            .unwrap()
            .file
            .unwrap()
        };

        let one = rules(&format!("\"{}:r\"", p(&ro)));
        assert_eq!(
            one,
            vec![FileRule {
                path: ro.clone(),
                access: FileRuleAccess::Read,
            }]
        );

        // Same directory twice (one spelling unnormalized): wider right wins.
        let merged = rules(&format!("\"{}/ro:r\", \"{}/./ro:rw\"", p(&root), p(&root)));
        assert_eq!(
            merged,
            vec![FileRule {
                path: ro.clone(),
                access: FileRuleAccess::ReadWrite,
            }]
        );
        let reversed = rules(&format!("\"{}/./ro:rw\", \"{}/ro:r\"", p(&root), p(&root)));
        assert_eq!(merged, reversed, "merge must not depend on writing order");

        // Parent `r` and child `rw` stay separate rules (the child overrides).
        let two = rules(&format!("\"{}:r\", \"{}:rw\"", p(&root), p(&nested)));
        assert_eq!(
            two,
            vec![
                FileRule {
                    path: root.clone(),
                    access: FileRuleAccess::Read,
                },
                FileRule {
                    path: nested.clone(),
                    access: FileRuleAccess::ReadWrite,
                },
            ]
        );

        // A symlink to a directory resolves to the directory itself.
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&rw, &link).unwrap();
            let via_link = rules(&format!("\"{}:rw\"", p(&link)));
            assert_eq!(
                via_link,
                vec![FileRule {
                    path: rw.clone(),
                    access: FileRuleAccess::ReadWrite,
                }]
            );
        }

        for bad in [
            format!("\"{}:w\"", p(&ro)),
            format!("\"{}:rwx\"", p(&ro)),
            format!("\"{}:R\"", p(&ro)),
            format!("\"{}\"", p(&ro)),
            ":r".to_string(),
            "\"relative/dir:r\"".to_string(),
            format!("\"{}:r\"", p(&plain)),
            format!("\"{}:r\"", p(&root.join("missing"))),
        ] {
            let e = sandbox_err(&program_with_sandbox(&format!(
                "sandbox = {{ file = [{bad}] }}\n"
            )));
            assert!(e.contains("file"), "{bad}: {e}");
        }

        for bad in ["file = \"x\"", "file = [1]", "file = {}"] {
            let e = sandbox_err(&program_with_sandbox(&format!("sandbox = {{ {bad} }}\n")));
            assert!(e.to_lowercase().contains("file"), "{bad}: {e}");
        }
    }

    /// 1.3: non-Linux platforms refuse `sandbox` even when the table is empty.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn sandbox_is_refused_off_linux() {
        for body in [
            "sandbox = {}",
            "sandbox = { cpu = 1 }",
            "sandbox = { file = [] }",
        ] {
            let e = app_of(&program_with_sandbox(&format!("{body}\n")))
                .unwrap_err()
                .to_string();
            assert!(e.contains("only supported on Linux"), "{body}: {e}");
        }
        assert!(
            app_of(&program_with_sandbox("")).is_ok(),
            "omitting the table stays valid"
        );
    }

    #[test]
    fn minimal_map_program_resolves() {
        let a = app_of("[program.api]\ncommand = \"python -m http.server 8000\"\n").unwrap();
        assert_eq!(a.name, "demo");
        let p = &a.programs[0];
        assert_eq!(p.name, "api");
        assert_eq!(p.command, "python");
        assert_eq!(p.args, vec!["-m", "http.server", "8000"]);
        assert_eq!(p.work_dir, PathBuf::from("/opt/demo"));
        // Four-layer cascade bottoms out at the built-in default `no`.
        assert_eq!(p.restart, RestartPolicy::No);
        assert_eq!(p.restart_backoff, 1.0);
        assert_eq!(p.log_max_size, Some(50 * 1024 * 1024)); // built-in default
        assert_eq!(p.log_rotate_keep, 2); // built-in default
    }

    /// 1.1: the removed `description` key is a hard break naming the old key
    /// and the `desc = "…"` rewrite (configuration spec).
    #[test]
    fn old_description_key_is_rejected_with_rewrite_snippet() {
        let err = app_of("[app]\ndescription = \"演示应用\"\n\n[program.a]\ncommand = \"x\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("description"), "{err}");
        assert!(err.contains("desc = \"演示应用\""), "{err}");
    }

    /// 1.1: the old `id` key is a hard break — the app name is the record file
    /// stem, and the error names both plus the `name = "<stem>"` rewrite.
    #[test]
    fn old_id_key_is_rejected_with_the_record_name() {
        let err = app_of("[app]\nid = \"demo\"\n\n[program.a]\ncommand = \"x\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("`id` was removed"), "{err}");
        assert!(err.contains("\"demo\""), "{err}");
        assert!(err.contains("name = \"demo\""), "{err}");
    }

    /// 1.1: `[app] name` is identity (the record file stem); `desc` is display
    /// text and keeps newlines.
    #[test]
    fn app_name_matches_the_record_name_and_desc_resolves() {
        let a = app_of(
            "[app]\nname = \"  demo  \"\ndesc = \"line1\\nline2\"\n\n\
             [program.a]\ncommand = \"x\"\n",
        )
        .unwrap();
        assert_eq!(a.name, "demo");
        assert_eq!(a.desc.as_deref(), Some("line1\nline2"), "newlines kept");

        // No declared name: the record stem is the name.
        let a = app_of("[program.a]\ncommand = \"x\"\n").unwrap();
        assert_eq!(a.name, "demo");
    }

    /// 1.1: a display-name-style `[app] name` (not the record stem) is
    /// rejected naming both and pointing at `desc`; a charset violation on a
    /// matching name is rejected too.
    #[test]
    fn display_name_style_app_name_is_rejected_with_the_desc_hint() {
        let err = app_of("[app]\nname = \"Demo App\"\n\n[program.a]\ncommand = \"x\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("\"Demo App\""), "{err}");
        assert!(err.contains("\"demo\""), "{err}");
        assert!(err.contains("desc"), "points at desc: {err}");

        let err = app_of("[app]\nname = \"demo.web\"\n\n[program.a]\ncommand = \"x\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("\"demo.web\""), "{err}");
        assert!(err.contains("\"demo\""), "{err}");
    }

    /// 1.2: desc bounds / character rules are shared by the app and program
    /// layers.
    #[test]
    fn desc_bounds_are_enforced_at_both_layers() {
        let long_desc = "d".repeat(2049);
        let desc_too_long = app_of(&format!(
            "[app]\ndesc = \"{long_desc}\"\n\n[program.a]\ncommand = \"x\"\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(desc_too_long.contains("2048"), "{desc_too_long}");

        let control = app_of("[app]\ndesc = \"a\\u0001b\"\n\n[program.a]\ncommand = \"x\"\n")
            .unwrap_err()
            .to_string();
        assert!(control.contains("control characters"), "{control}");

        let program_control = app_of("[program.a]\ncommand = \"x\"\ndesc = \"a\\u0001b\"\n")
            .unwrap_err()
            .to_string();
        assert!(program_control.contains("program[a]"), "{program_control}");
        assert!(
            program_control.contains("control characters"),
            "{program_control}"
        );
    }

    /// 1.2: an `adhoc/` record is not an app — only `desc` is accepted.
    #[test]
    fn standalone_records_reject_app_identity_keys() {
        for key in ["id = \"agent\"", "name = \"采集代理\""] {
            let raw: AppRaw = toml::from_str(&format!(
                "[app]\n{key}\n\n[program.agent]\ncommand = \"x\"\n"
            ))
            .unwrap();
            let err = resolve_standalone(Path::new("/opt/app.d/adhoc/agent.toml"), &raw, None)
                .unwrap_err()
                .to_string();
            assert!(err.contains("not an app"), "{err}");
            assert!(err.contains("only accepts `desc`"), "{err}");
        }

        let raw: AppRaw =
            toml::from_str("[app]\ndesc = 'collector'\n\n[program.agent]\ncommand = \"x\"\n")
                .unwrap();
        let a = resolve_standalone(Path::new("/opt/app.d/adhoc/agent.toml"), &raw, None).unwrap();
        assert_eq!(a.desc.as_deref(), Some("collector"));
        // The old `[app] desc` is folded into the program as its description
        // (design D3).
        assert_eq!(a.programs[0].desc.as_deref(), Some("collector"));
    }

    /// run-daemon-first D9 / configuration spec: the built-in `app_dir` name
    /// is `app.d` (production default /etc/appkeeper/app.d), and an explicit
    /// `app_dir = "apps"` still fully overrides it.
    #[test]
    fn app_dir_defaults_to_app_d_and_explicit_wins() {
        assert_eq!(DaemonSettings::default().app_dir, PathBuf::from("app.d"));
        // No explicit key → the default name.
        let cfg: DaemonConfig = toml::from_str("[daemon]\nlog_dir = \"/tmp/x\"\n").unwrap();
        assert_eq!(cfg.daemon.app_dir, PathBuf::from("app.d"));
        // Explicit value (including the old name) wins.
        let cfg: DaemonConfig = toml::from_str("[daemon]\napp_dir = \"apps\"\n").unwrap();
        assert_eq!(cfg.daemon.app_dir, PathBuf::from("apps"));
        let cfg: DaemonConfig = toml::from_str("[daemon]\napp_dir = \"/srv/app.d\"\n").unwrap();
        assert_eq!(cfg.daemon.app_dir, PathBuf::from("/srv/app.d"));
    }

    /// run-daemon-first D9 / process-management spec: the built-in `startsecs`
    /// default is 3.0 when all four cascade layers are unset, and any explicit
    /// declaration overrides it.
    #[test]
    fn startsecs_defaults_to_three_and_explicit_wins() {
        // Four layers unset (program / app / app-default / built-in).
        let a = app_of("[program.api]\ncommand = 'x'\n").unwrap();
        assert_eq!(a.programs[0].startsecs, 3.0);
        // The [app] layer overrides.
        let a = app_of("[app]\nstartsecs = 1.0\n[program.api]\ncommand = 'x'\n").unwrap();
        assert_eq!(a.programs[0].startsecs, 1.0);
        // The [app-default] layer overrides.
        let raw: AppRaw = toml::from_str("[program.api]\ncommand = 'x'\n").unwrap();
        let defaults = AppDefaults {
            startsecs: Some(7.5),
            ..Default::default()
        };
        let app = resolve_app(
            "demo",
            Path::new("/opt/demo/appkeeper.toml"),
            &raw,
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(app.programs[0].startsecs, 7.5);
        // The program layer wins over all.
        let a = app_of("[app]\nstartsecs = 1.0\n[program.api]\ncommand = 'x'\nstartsecs = 0.5\n")
            .unwrap();
        assert_eq!(a.programs[0].startsecs, 0.5);
    }

    #[test]
    fn log_rotation_defaults_and_opt_out() {
        let a = app_of("[program.a]\ncommand=\"x\"\nlog = { max_size = \"0\" }\n").unwrap();
        assert_eq!(a.programs[0].log_max_size, None); // "0" disables rotation
        let b = app_of("[program.a]\ncommand=\"x\"\nlog = { max_size = \"10MB\", keep = 3 }\n")
            .unwrap();
        assert_eq!(b.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(b.programs[0].log_rotate_keep, 3);
        // Absent `log` keeps the built-in 50MB / 2.
        let c = app_of("[program.a]\ncommand=\"x\"\n").unwrap();
        assert_eq!(c.programs[0].log_max_size, Some(50 * 1024 * 1024));
        assert_eq!(c.programs[0].log_rotate_keep, 2);
    }

    /// configuration: the inline table and the `[program.x.log]` section form
    /// are equivalent, and unknown keys inside `log` are rejected.
    #[test]
    fn log_table_forms_are_equivalent() {
        let inline =
            app_of("[program.a]\ncommand=\"x\"\nlog = { max_size = \"10MB\", keep = 3 }\n")
                .unwrap();
        let section = app_of(
            "[program.a]\ncommand=\"x\"\n\n[program.a.log]\nmax_size = \"10MB\"\nkeep = 3\n",
        )
        .unwrap();
        assert_eq!(
            (
                inline.programs[0].log_max_size,
                inline.programs[0].log_rotate_keep
            ),
            (
                section.programs[0].log_max_size,
                section.programs[0].log_rotate_keep
            )
        );
        let msg = format!(
            "{:#}",
            app_of("[program.a]\ncommand=\"x\"\nlog = { bogus = 1 }\n")
                .err()
                .unwrap()
        );
        assert!(msg.contains("bogus") || msg.contains("unknown"), "{msg}");
    }

    /// configuration: `log.max_size` and `log.keep` merge field-wise across
    /// layers, so a program that only overrides the size keeps the app default
    /// for the archive count.
    #[test]
    fn log_fields_merge_per_field() {
        let a = app_of(
            "[app]\nlog = { keep = 5 }\n\n[program.a]\ncommand=\"x\"\nlog = { max_size = \"10MB\" }\n",
        )
        .unwrap();
        assert_eq!(a.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(a.programs[0].log_rotate_keep, 5);
        // Program-level wins when both layers set the same field.
        let b = app_of(
            "[app]\nlog = { keep = 5, max_size = \"1MB\" }\n\n[program.a]\ncommand=\"x\"\nlog = { max_size = \"10MB\" }\n",
        )
        .unwrap();
        assert_eq!(b.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(b.programs[0].log_rotate_keep, 5);
    }

    /// configuration: `log.file` merges field-wise across program > app >
    /// app-default, inline and section forms are equivalent, `file = false`
    /// coexists with rotation keys, and non-boolean values are rejected.
    #[test]
    fn log_file_merges_and_validates() {
        let raw: AppRaw =
            toml::from_str("[program.a]\ncommand = \"x\"\nlog = { max_size = \"10MB\" }\n")
                .unwrap();
        let defaults = AppDefaults {
            log: Some(LogOptions {
                file: Some(true),
                keep: Some(5),
                ..Default::default()
            }),
            ..Default::default()
        };
        let a = resolve_app(
            "demo",
            Path::new("/opt/demo/appkeeper.toml"),
            &raw,
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(a.programs[0].log_file, Some(true));
        assert_eq!(a.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(
            a.programs[0].log_rotate_keep, 5,
            "file merge keeps other fields"
        );

        let app_layer = app_of(
            "[app]\nlog = { file = true, keep = 5 }\n\n\
             [program.a]\ncommand = \"x\"\nlog = { max_size = \"10MB\" }\n",
        )
        .unwrap();
        assert_eq!(app_layer.programs[0].log_file, Some(true));
        assert_eq!(app_layer.programs[0].log_rotate_keep, 5);

        let b = app_of(
            "[app]\nlog = { file = true }\n\n\
             [program.a]\ncommand = \"x\"\nlog = { file = false }\n\n\
             [program.b]\ncommand = \"x\"\n",
        )
        .unwrap();
        let pa = b.programs.iter().find(|p| p.name == "a").unwrap();
        let pb = b.programs.iter().find(|p| p.name == "b").unwrap();
        assert_eq!(pa.log_file, Some(false), "program override wins");
        assert_eq!(pb.log_file, Some(true), "sibling keeps the app default");

        let inline = app_of(
            "[program.a]\ncommand = \"x\"\nlog = { file = false, max_size = \"10MB\", keep = 1 }\n",
        )
        .unwrap();
        let section = app_of(
            "[program.a]\ncommand = \"x\"\n\n[program.a.log]\nfile = false\nmax_size = \"10MB\"\nkeep = 1\n",
        )
        .unwrap();
        assert_eq!(inline.programs[0].log_file, section.programs[0].log_file);
        assert_eq!(inline.programs[0].log_file, Some(false));
        assert_eq!(inline.programs[0].log_rotate_keep, 1);

        let unset = app_of("[program.a]\ncommand = \"x\"\n").unwrap();
        assert_eq!(unset.programs[0].log_file, None, "host default applies");

        // A program-level `file` overrides the `[app-default]` layer too.
        let raw: AppRaw = toml::from_str("[program.a]\ncommand = \"x\"\n").unwrap();
        let defaults = AppDefaults {
            log: Some(LogOptions {
                file: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let layered = resolve_app(
            "demo",
            Path::new("/opt/demo/appkeeper.toml"),
            &raw,
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(layered.programs[0].log_file, Some(true));

        for bad in [
            "[program.a]\ncommand = \"x\"\nlog = { file = \"false\" }\n",
            "[program.a]\ncommand = \"x\"\nlog = { file = 1 }\n",
        ] {
            let msg = format!("{:#}", app_of(bad).err().expect("non-bool file rejected"));
            assert!(
                msg.contains("file") && msg.to_lowercase().contains("bool"),
                "{bad}: {msg}"
            );
        }
    }

    /// configuration: the removed flat keys are a hard error with a rewrite
    /// snippet, at every layer that used to accept them.
    #[test]
    fn legacy_flat_log_keys_are_rejected_with_a_rewrite() {
        let msg = format!(
            "{:#}",
            app_of("[program.a]\ncommand=\"x\"\nlog_max_size = \"10MB\"\nlog_rotate_keep = 3\n")
                .err()
                .unwrap()
        );
        assert!(
            msg.contains("log_max_size")
                && msg.contains("log_rotate_keep")
                && msg.contains("log = {")
                && msg.contains("max_size = \"10MB\"")
                && msg.contains("keep = 3"),
            "{msg}"
        );
        let app_msg = format!(
            "{:#}",
            app_of("[app]\nlog_max_size = \"1MB\"\n\n[program.a]\ncommand=\"x\"\n")
                .err()
                .unwrap()
        );
        assert!(
            app_msg.contains("log_max_size") && app_msg.contains("log = {"),
            "{app_msg}"
        );
    }

    /// configuration: generated snapshots write `log` as a section table
    /// (`[program.x.log]`), which re-parses to the same policy.
    #[test]
    fn snapshot_serializes_log_as_a_section_table() {
        let raw: AppRaw =
            toml::from_str("[program.a]\ncommand = 'x'\nlog = { max_size = \"10MB\", keep = 3 }\n")
                .unwrap();
        let text = toml::to_string_pretty(&raw).unwrap();
        assert!(text.contains("[program.a.log]"), "{text}");
        let back: AppRaw = toml::from_str(&text).unwrap();
        let a = resolve_app("demo", Path::new("/opt/demo/a.toml"), &back, None).unwrap();
        assert_eq!(a.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(a.programs[0].log_rotate_keep, 3);
    }

    #[test]
    fn default_log_dir_is_absolute() {
        let d = DaemonSettings::default();
        assert!(d.log_dir.is_absolute());
        #[cfg(unix)]
        assert_eq!(d.log_dir, PathBuf::from("/tmp/appkeeper/logs"));
    }

    #[test]
    fn daemon_rejects_relative_or_empty_log_dir() {
        let rel: DaemonConfig = toml::from_str("[daemon]\nlog_dir = \"logs\"\n").unwrap();
        let err = rel.validate().unwrap_err().to_string();
        assert!(
            err.contains("daemon.log_dir"),
            "error must name the field: {err}"
        );
        assert!(err.contains("absolute"), "error must state the rule: {err}");
        let empty: DaemonConfig = toml::from_str("[daemon]\nlog_dir = \"\"\n").unwrap();
        assert!(empty.validate().is_err());
        // An absolute path needs a drive letter on Windows (escaped for a
        // TOML basic string).
        let ok_dir = if cfg!(windows) {
            "C:\\\\var\\\\log\\\\appkeeper"
        } else {
            "/var/log/appkeeper"
        };
        let ok: DaemonConfig =
            toml::from_str(&format!("[daemon]\nlog_dir = \"{ok_dir}\"\n")).unwrap();
        ok.validate().unwrap();
    }

    /// harden-daemon-autostart 2.1: the effective state dir resolves
    /// explicit config → $STATE_DIRECTORY → platform State default; the pure
    /// resolver drives every branch from synthetic inputs, so the Linux test
    /// run also covers the Windows and root/non-root paths.
    #[test]
    fn state_dir_resolution_order() {
        // Explicit configuration wins over a present STATE_DIRECTORY.
        let explicit_first = StateDirEnv {
            explicit: Some(PathBuf::from("/srv/appkeeper/state")),
            state_directory: Some("/var/lib/appkeeper/0".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&explicit_first),
            Some(PathBuf::from("/srv/appkeeper/state"))
        );
        // STATE_DIRECTORY (systemd StateDirectory injection) wins over the
        // platform defaults; the first entry of the colon list is used.
        let injected = StateDirEnv {
            state_directory: Some("/var/lib/appkeeper/0:/var/lib/appkeeper".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&injected),
            Some(PathBuf::from("/var/lib/appkeeper/0"))
        );
        // Unix root: /var/lib/appkeeper/<uid>.
        let root = StateDirEnv {
            uid: 0,
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&root),
            Some(PathBuf::from("/var/lib/appkeeper/0"))
        );
        // Unix non-root: $XDG_STATE_HOME/appkeeper, else ~/.local/state.
        let xdg = StateDirEnv {
            uid: 1000,
            home: Some("/home/ak".into()),
            xdg_state_home: Some("/xdg/state".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&xdg),
            Some(PathBuf::from("/xdg/state/appkeeper"))
        );
        let home = StateDirEnv {
            uid: 1000,
            home: Some("/home/ak".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&home),
            Some(PathBuf::from("/home/ak/.local/state/appkeeper"))
        );
        // Nothing derivable (no HOME): None — the caller falls back to
        // log_dir with a warning instead of refusing to start.
        let nothing = StateDirEnv {
            uid: 1000,
            ..StateDirEnv::default()
        };
        assert_eq!(resolve_state_dir(&nothing), None);
    }

    /// Windows branches of the state-dir default (service vs console run
    /// mode), driven from synthetic inputs so Linux covers them
    /// (harden-daemon-autostart 2.1).
    #[test]
    fn state_dir_windows_service_and_console_defaults() {
        // Expectations are built with the same `PathBuf::join` the resolver
        // uses, so the assertion is about the ANCHOR + suffix layout, not the
        // separator a host platform would render (the resolver runs on every
        // platform; on Linux the components still concatenate verbatim).
        let service = StateDirEnv {
            windows: true,
            service_mode: true,
            program_data: Some(r"C:\ProgramData".into()),
            local_app_data: Some(r"C:\Users\ak\AppData\Local".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&service),
            Some(
                PathBuf::from(r"C:\ProgramData")
                    .join("appkeeper")
                    .join("state")
            )
        );
        let console = StateDirEnv {
            windows: true,
            service_mode: false,
            program_data: Some(r"C:\ProgramData".into()),
            local_app_data: Some(r"C:\Users\ak\AppData\Local".into()),
            ..StateDirEnv::default()
        };
        assert_eq!(
            resolve_state_dir(&console),
            Some(
                PathBuf::from(r"C:\Users\ak\AppData\Local")
                    .join("appkeeper")
                    .join("state")
            )
        );
        // Missing anchors → None (the runtime falls back to log_dir).
        let no_anchor = StateDirEnv {
            windows: true,
            service_mode: true,
            ..StateDirEnv::default()
        };
        assert_eq!(resolve_state_dir(&no_anchor), None);
    }

    /// harden-daemon-autostart 5.1: the Windows default config path is the
    /// machine-level `%ProgramData%` file, with the legacy `%APPDATA%` file
    /// as a read fallback only when the machine-level one is missing; Linux
    /// stays `/etc/appkeeper/daemon.toml`. The pure resolver drives all six
    /// cases from synthetic inputs.
    #[test]
    fn default_config_path_windows_machine_level_and_legacy_fallback() {
        let pd = r"C:\ProgramData";
        let ad = r"C:\Users\alice\AppData\Roaming";
        let new_path = || {
            PathBuf::from(r"C:\ProgramData")
                .join("appkeeper")
                .join("daemon.toml")
        };
        let old_path = || {
            PathBuf::from(r"C:\Users\alice\AppData\Roaming")
                .join("appkeeper")
                .join("daemon.toml")
        };
        // 1. Machine-level path exists → it, even when the legacy one does too.
        let both = ConfigPathEnv {
            windows: true,
            program_data: Some(pd.into()),
            appdata: Some(ad.into()),
            program_data_exists: true,
            appdata_exists: true,
            ..ConfigPathEnv::default()
        };
        assert_eq!(resolve_default_config_path(&both), new_path());
        // 2. New missing + old exists → the legacy fallback (spec: 旧 Windows
        //    配置路径兼容回退).
        let fallback = ConfigPathEnv {
            windows: true,
            program_data: Some(pd.into()),
            appdata: Some(ad.into()),
            program_data_exists: false,
            appdata_exists: true,
            ..ConfigPathEnv::default()
        };
        assert_eq!(resolve_default_config_path(&fallback), old_path());
        // 3. Both missing → the machine-level path (fresh installs land there).
        let neither = ConfigPathEnv {
            windows: true,
            program_data: Some(pd.into()),
            appdata: Some(ad.into()),
            program_data_exists: false,
            appdata_exists: false,
            ..ConfigPathEnv::default()
        };
        assert_eq!(resolve_default_config_path(&neither), new_path());
        // 4. Linux is untouched: /etc/appkeeper/daemon.toml regardless.
        let linux = ConfigPathEnv {
            windows: false,
            ..ConfigPathEnv::default()
        };
        assert_eq!(
            resolve_default_config_path(&linux),
            PathBuf::from("/etc/appkeeper/daemon.toml")
        );
        // 5. %ProgramData% unset entirely → the legacy anchor is the only
        //    usable one (mirror of the pre-5.1 corner).
        let no_pd = ConfigPathEnv {
            windows: true,
            appdata: Some(ad.into()),
            appdata_exists: true,
            ..ConfigPathEnv::default()
        };
        assert_eq!(resolve_default_config_path(&no_pd), old_path());
        // 6. No anchors at all → the USERPROFILE corner shape the pre-5.1
        //    code used.
        let nothing = ConfigPathEnv {
            windows: true,
            user_profile: Some(r"C:\Users\alice".into()),
            ..ConfigPathEnv::default()
        };
        assert_eq!(
            resolve_default_config_path(&nothing),
            PathBuf::from(r"C:\Users\alice")
                .join("AppData")
                .join("Roaming")
                .join("appkeeper")
                .join("daemon.toml")
        );
    }

    /// harden-daemon-autostart 5.3: the migration target is detected only
    /// when the CLI resolved the config to the legacy `%APPDATA%` default —
    /// any other path (a `-c` path, the machine-level path itself) and the
    /// Linux platform yield `None`.
    #[test]
    fn legacy_config_migration_target_detection() {
        let env = ConfigPathEnv {
            windows: true,
            program_data: Some(r"C:\ProgramData".into()),
            appdata: Some(r"C:\Users\alice\AppData\Roaming".into()),
            ..ConfigPathEnv::default()
        };
        let target = PathBuf::from(r"C:\ProgramData")
            .join("appkeeper")
            .join("daemon.toml");
        // The fallback hit: config path IS the legacy default.
        assert_eq!(
            legacy_config_migration_target(
                &env,
                &PathBuf::from(r"C:\Users\alice\AppData\Roaming")
                    .join("appkeeper")
                    .join("daemon.toml")
            ),
            Some(target.clone())
        );
        // An explicit -c path (anything else) is not the fallback.
        assert_eq!(
            legacy_config_migration_target(&env, Path::new(r"C:\conf.toml")),
            None
        );
        // The machine-level path itself is not the fallback either.
        assert_eq!(legacy_config_migration_target(&env, &target), None);
        // Linux never reports a migration target.
        let linux = ConfigPathEnv {
            windows: false,
            ..ConfigPathEnv::default()
        };
        assert_eq!(
            legacy_config_migration_target(
                &linux,
                Path::new(r"C:\Users\alice\AppData\Roaming\appkeeper\daemon.toml")
            ),
            None
        );
        // %ProgramData% missing → no target to point at.
        let no_pd = ConfigPathEnv {
            windows: true,
            appdata: Some(r"C:\Users\alice\AppData\Roaming".into()),
            ..ConfigPathEnv::default()
        };
        assert_eq!(
            legacy_config_migration_target(
                &no_pd,
                &PathBuf::from(r"C:\Users\alice\AppData\Roaming")
                    .join("appkeeper")
                    .join("daemon.toml")
            ),
            None
        );
    }

    /// harden-daemon-autostart 2.1/2.2: a relative or empty state_dir is
    /// rejected at load time and by the `config --set` parser; an absolute
    /// one passes both.
    #[test]
    fn state_dir_must_be_absolute_when_configured() {
        let rel: DaemonConfig = toml::from_str("[daemon]\nstate_dir = \"state\"\n").unwrap();
        let err = rel.validate().unwrap_err().to_string();
        assert!(
            err.contains("daemon.state_dir") && err.contains("absolute"),
            "{err}"
        );
        let empty: DaemonConfig = toml::from_str("[daemon]\nstate_dir = \"\"\n").unwrap();
        let err = empty.validate().unwrap_err().to_string();
        assert!(
            err.contains("daemon.state_dir") && err.contains("empty"),
            "{err}"
        );
        let ok: DaemonConfig =
            toml::from_str("[daemon]\nstate_dir = \"/var/lib/appkeeper/data\"\n").unwrap();
        ok.validate().unwrap();
        // The set parser applies the same gate up front (all-or-nothing).
        let err = parse_sets(&["state_dir=state".to_string()])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("state_dir") && err.contains("absolute"),
            "{err}"
        );
        assert!(parse_sets(&["state_dir=".to_string()]).is_err());
        assert!(parse_sets(&["state_dir=/var/lib/appkeeper/data".to_string()]).is_ok());
    }

    /// harden-daemon-autostart 2.2: state_dir round-trips through the config
    /// engine — set persists, get prints the file value, delete falls back to
    /// the derived platform default, and whole-config validation still gates
    /// (an absolute state_dir cannot be smuggled in as a relative one).
    #[test]
    fn state_dir_set_get_delete_roundtrip() {
        let text = "[daemon]\nsocket = \"/tmp/ak.sock\"\n";
        let rendered = config_apply_sets(
            text,
            &[(
                "state_dir".to_string(),
                KeyValue::Str("/var/lib/appkeeper/data".to_string()),
            )],
        )
        .unwrap();
        assert!(
            rendered.contains("state_dir = \"/var/lib/appkeeper/data\""),
            "{rendered}"
        );
        assert_eq!(
            config_effective_value(Some(&rendered), "state_dir").unwrap(),
            "/var/lib/appkeeper/data"
        );
        match config_apply_deletes(&rendered, &["state_dir".to_string()]).unwrap() {
            DeleteOutcome::Changed(removed) => {
                assert!(!removed.contains("state_dir ="), "{removed}");
                let v = config_effective_value(Some(&removed), "state_dir").unwrap();
                // Documented platform defaults (see resolve_state_dir): root
                // gets `/var/lib/appkeeper/<uid>`, non-root ends with
                // `appkeeper` (XDG / ~/.local/state). The acceptance image runs
                // the suite as root, so both shapes are valid here.
                let root_default = format!("/var/lib/appkeeper/{}", effective_uid());
                assert!(
                    Path::new(&v).is_absolute() && (v.ends_with("appkeeper") || v == root_default),
                    "the derived default is this environment's appkeeper state dir: {v:?}"
                );
            }
            other => panic!("expected Changed, got {other:?}"),
        }
    }

    #[test]
    fn command_and_args_are_mutually_exclusive() {
        let r = app_of("[program.api]\ncommand = \"python -m x\"\nargs = [\"-m\", \"x\"]\n");
        assert!(r.is_err());
    }

    #[test]
    fn four_layer_priority() {
        let defaults: AppDefaults =
            toml::from_str("restart_backoff = 2.0\nrestart = \"always\"\n").unwrap();
        let raw: AppRaw = toml::from_str(
            "[app]\nrestart = \"on-failure\"\n\n[program.a]\ncommand = \"x\"\nrestart = \"no\"\n\n[program.b]\ncommand = \"y\"\n",
        )
        .unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, Some(&defaults)).unwrap();
        let pa = a.programs.iter().find(|p| p.name == "a").unwrap();
        let pb = a.programs.iter().find(|p| p.name == "b").unwrap();
        assert_eq!(pa.restart, RestartPolicy::No); // program explicit wins
        assert_eq!(pb.restart, RestartPolicy::OnFailure); // [app] beats [app-default]
        assert_eq!(pb.restart_backoff, 2.0); // [app-default] fills the gap
    }

    /// configuration: the deprecated aliases merge into `restart` per layer;
    /// mixing the new and old fields in one layer is rejected; the
    /// `autostart = true` + `autorestart = "never"` combination maps to `no`.
    #[test]
    fn restart_aliases_merge_and_reject_mixing() {
        // autostart = false → no (app layer).
        let raw: AppRaw =
            toml::from_str("[app]\nautostart = false\n[program.a]\ncommand = \"x\"\n").unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::No);

        // autostart = true + autorestart = "never" → no (with a warning).
        let raw: AppRaw = toml::from_str(
            "[app]\nautostart = true\nautorestart = \"never\"\n[program.a]\ncommand = \"x\"\n",
        )
        .unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::No);

        // autostart = true alone keeps the old pull-up behavior → always.
        let raw: AppRaw =
            toml::from_str("[app]\nautostart = true\n[program.a]\ncommand = \"x\"\n").unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::Always);

        // Same-layer mixing (app) is rejected.
        let raw: AppRaw = toml::from_str(
            "[app]\nrestart = \"always\"\nautorestart = \"on-failure\"\n[program.a]\ncommand = \"x\"\n",
        )
        .unwrap();
        let err = resolve_app("demo", Path::new("x.toml"), &raw, None)
            .err()
            .expect("mixing must be rejected")
            .to_string();
        assert!(err.contains("cannot be mixed"), "{err}");

        // Same-layer mixing (program) is rejected too.
        let raw: AppRaw = toml::from_str(
            "[program.a]\ncommand = \"x\"\nrestart = \"always\"\nautorestart = \"on-failure\"\n",
        )
        .unwrap();
        assert!(resolve_app("demo", Path::new("x.toml"), &raw, None).is_err());

        // Boolean false ≡ no (tolerant parse).
        let raw: AppRaw =
            toml::from_str("[program.a]\ncommand = \"x\"\nrestart = false\n").unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::No);
        // Boolean true ≡ always.
        let raw: AppRaw = toml::from_str("[program.a]\ncommand = \"x\"\nrestart = true\n").unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::Always);
        // The legacy literal `never` still parses as `no`.
        let raw: AppRaw =
            toml::from_str("[program.a]\ncommand = \"x\"\nrestart = \"never\"\n").unwrap();
        let a = resolve_app("demo", Path::new("x.toml"), &raw, None).unwrap();
        assert_eq!(a.programs[0].restart, RestartPolicy::No);
        // Unknown literal is rejected.
        assert!(
            toml::from_str::<AppRaw>("[program.a]\ncommand = \"x\"\nrestart = \"bogus\"\n")
                .is_err()
        );
    }

    /// configuration: the four `restart` literals round-trip through
    /// serialization as their canonical docker names.
    #[test]
    fn restart_policy_round_trips() {
        for (lit, want) in [
            ("no", RestartPolicy::No),
            ("on-failure", RestartPolicy::OnFailure),
            ("always", RestartPolicy::Always),
            ("unless-stopped", RestartPolicy::UnlessStopped),
        ] {
            assert_eq!(parse_restart_literal(lit).unwrap(), want, "{lit}");
            assert_eq!(want.as_str(), lit);
        }
        assert!(
            parse_restart_literal("never").is_ok(),
            "legacy alias accepted"
        );
        assert!(parse_restart_literal("nope").is_err());
        // restart decisions per policy.
        assert!(!RestartPolicy::No.pulls_up(false));
        assert!(
            RestartPolicy::Always.pulls_up(true),
            "always ignores records"
        );
        assert!(RestartPolicy::OnFailure.pulls_up(false));
        assert!(!RestartPolicy::UnlessStopped.pulls_up(true));
        assert!(RestartPolicy::UnlessStopped.pulls_up(false));
        assert!(!RestartPolicy::No.restarts_on_exit(Some(1), &[0]));
        assert!(RestartPolicy::Always.restarts_on_exit(Some(0), &[0]));
        assert!(RestartPolicy::UnlessStopped.restarts_on_exit(Some(0), &[0]));
        assert!(!RestartPolicy::OnFailure.restarts_on_exit(Some(0), &[0]));
        assert!(RestartPolicy::OnFailure.restarts_on_exit(Some(3), &[0]));
        assert!(
            RestartPolicy::OnFailure.restarts_on_exit(None, &[0]),
            "signal = failure"
        );
    }

    #[test]
    fn health_check_dispatch() {
        let a = app_of(
            "[program.a]\ncommand=\"x\"\nhealth_check = \"http://h/health\"\n\n\
             [program.b]\ncommand=\"x\"\nhealth_check = \"tcp://127.0.0.1:5432\"\n\n\
             [program.c]\ncommand=\"x\"\nhealth_check = \"curl -fsS http://h/\"\n",
        )
        .unwrap();
        let p = |n: &str| a.programs.iter().find(|p| p.name == n).unwrap();
        assert!(matches!(
            &p("a").health.as_ref().unwrap().kind,
            HealthKind::Http { .. }
        ));
        assert!(matches!(
            &p("b").health.as_ref().unwrap().kind,
            HealthKind::Tcp { .. }
        ));
        assert!(matches!(
            &p("c").health.as_ref().unwrap().kind,
            HealthKind::Exec { .. }
        ));
    }

    #[test]
    fn tcp_health_requires_port() {
        assert!(app_of("[program.a]\ncommand=\"x\"\nhealth_check = \"tcp://no-port\"\n").is_err());
    }

    #[test]
    fn daemon_rejects_app_entries() {
        let r: Result<DaemonConfig, _> =
            toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\n\n[[app]]\nname = \"x\"\n");
        assert!(r.is_err(), "[[app]] must be rejected in daemon config");
    }

    #[test]
    fn validate_all_detects_unknown_dependency_and_cycle() {
        let a = app_of("[program.a]\ncommand=\"x\"\ndepends_on = [\"b\"]\n\n[program.b]\ncommand=\"y\"\ndepends_on = [\"a\"]\n").unwrap();
        assert!(validate_all(&[a]).is_err());
        let b = app_of("[program.a]\ncommand=\"x\"\ndepends_on = [\"ghost\"]\n").unwrap();
        assert!(validate_all(&[b]).is_err());
        let c = app_of("[program.a]\ncommand=\"x\"\n").unwrap();
        assert!(validate_all(&[c]).is_ok());
    }

    /// configuration: a program name duplicated across two registered apps is
    /// refused and the error names the program AND both conflicting apps
    /// (glossary 标识符不变量: program names are globally unique).
    #[test]
    fn validate_all_duplicate_program_names_both_apps() {
        let raw: AppRaw = toml::from_str("[program.dup]\ncommand='x'\n").unwrap();
        let alpha =
            resolve_app("alpha", Path::new("/opt/alpha/appkeeper.toml"), &raw, None).unwrap();
        let beta = resolve_app("beta", Path::new("/opt/beta/appkeeper.toml"), &raw, None).unwrap();
        let err = validate_all(&[alpha, beta])
            .err()
            .expect("duplicate refused");
        let msg = err.to_string();
        assert!(
            msg.contains("dup") && msg.contains("alpha") && msg.contains("beta"),
            "error must name the program and both apps: {msg}"
        );
    }

    // -- standalone program records (add-standalone-programs D2) -------------

    /// A standalone record is resolved from its path: the file stem names it,
    /// every program is owner-less and the record is flagged standalone.
    fn standalone_of(name: &str, toml_text: &str) -> ResolvedApp {
        let raw: AppRaw = toml::from_str(toml_text).unwrap();
        let path = PathBuf::from(format!("/opt/app.d/adhoc/{name}.toml"));
        resolve_standalone(&path, &raw, None).unwrap()
    }

    /// 1.3 (new format): a run record without `[app]` — program-level fields
    /// only, `desc` is `None`, no app identity.
    #[test]
    fn resolve_standalone_new_format_has_no_app_and_no_description() {
        let a = standalone_of(
            "agent",
            "[program.agent]\ncommand = \"./agent --serve\"\nrestart = \"unless-stopped\"\n",
        );
        assert!(a.standalone);
        assert_eq!(a.name, "agent");
        assert_eq!(a.path, Path::new("/opt/app.d/adhoc/agent.toml"));
        assert!(a.desc.is_none());
        assert_eq!(a.programs.len(), 1);
        let p = &a.programs[0];
        assert_eq!(p.name, "agent");
        assert!(p.is_standalone());
        assert_eq!(p.owner(), None);
        assert_eq!(p.owner_label(), "-");
        assert_eq!(p.restart, RestartPolicy::UnlessStopped);
        assert_eq!(p.restart_backoff, 1.0, "built-in fallback");
    }

    /// 1.3 (old format): an `adhoc/` record that still carries `[app]` keeps
    /// the metadata and uses the app layer as a fallback for restart and
    /// backoff — it never becomes an app record (owner stays `None`).
    #[test]
    fn resolve_standalone_old_format_uses_app_table_as_metadata_and_defaults() {
        let a = standalone_of(
            "agent",
            "[app]\ndesc = \"old run product\"\nrestart = \"always\"\nrestart_backoff = 7.5\n\n\
             [program.agent]\ncommand = \"./agent\"\n",
        );
        assert!(a.standalone);
        assert_eq!(a.desc.as_deref(), Some("old run product"));
        let p = &a.programs[0];
        assert!(p.is_standalone(), "old `[app]` must not create ownership");
        assert_eq!(p.owner(), None);
        assert_eq!(
            p.restart,
            RestartPolicy::Always,
            "app layer is the fallback"
        );
        assert_eq!(p.restart_backoff, 7.5);
    }

    /// 1.3: program-level values win over the old `[app]` fallback.
    #[test]
    fn resolve_standalone_program_fields_override_old_app_table() {
        let a = standalone_of(
            "agent",
            "[app]\nrestart = \"always\"\nrestart_backoff = 7.5\n\n\
             [program.agent]\ncommand = \"./agent\"\nrestart = \"no\"\nrestart_backoff = 2.5\n",
        );
        let p = &a.programs[0];
        assert_eq!(p.restart, RestartPolicy::No);
        assert_eq!(p.restart_backoff, 2.5);
    }

    /// A regular app resolution is never `standalone`, and its programs carry
    /// the app name as the owner.
    #[test]
    fn resolve_app_is_not_standalone() {
        let a = app_of("[program.api]\ncommand = \"x\"\n").unwrap();
        assert!(!a.standalone);
        assert_eq!(a.programs[0].owner(), Some("demo"));
        assert_eq!(a.programs[0].owner_label(), "demo");
        assert!(!a.programs[0].is_standalone());
    }

    /// Ownership is not part of the definition hash: resolving the same file
    /// as an app and as a standalone record yields the same hash, so adopting
    /// a record never flaps the pending "changed" state.
    #[test]
    fn def_hash_ignores_ownership() {
        let raw: AppRaw = toml::from_str("[program.agent]\ncommand='x'\n").unwrap();
        // Same path for both so path-derived defaults (e.g. `work_dir`) match;
        // only ownership differs.
        let path = Path::new("/opt/adhoc/agent.toml");
        let app = resolve_app("agent", path, &raw, None).unwrap();
        let standalone = resolve_standalone(path, &raw, None).unwrap();
        assert_eq!(app.programs[0].hash, standalone.programs[0].hash);
    }

    /// unify-name-desc 1.2/D2: `desc` is display metadata, never part of the
    /// definition hash — a desc-only edit must not surface as pending.
    #[test]
    fn def_hash_ignores_desc() {
        let path = Path::new("/opt/shop/appkeeper.toml");
        let with = |desc: &str| -> AppRaw {
            toml::from_str(&format!(
                "[app]\ndesc = \"{desc}\"\n\n[program.web]\ncommand = 'x'\ndesc = \"{desc}\"\n"
            ))
            .unwrap()
        };
        let a = resolve_app("shop", path, &with("first"), None).unwrap();
        let b = resolve_app("shop", path, &with("second"), None).unwrap();
        assert_eq!(
            a.programs[0].hash, b.programs[0].hash,
            "a desc-only edit keeps the definition hash"
        );
    }

    /// unify-name-desc 1.2: `desc` is not a defaultable runtime field, so the
    /// daemon's `[app-default]` layer rejects it instead of silently ignoring
    /// it.
    #[test]
    fn app_defaults_reject_desc() {
        let err = toml::from_str::<AppDefaults>("desc = \"统一说明\"\n")
            .expect_err("app-default must not accept desc")
            .to_string();
        assert!(
            err.contains("desc"),
            "the error names the rejected key: {err}"
        );
    }

    /// 1.4: a program name duplicated between an app and a standalone record
    /// is refused, and the message names the standalone record.
    #[test]
    fn validate_all_rejects_program_duplicated_between_app_and_standalone() {
        let app = app_of("[program.dup]\ncommand='x'\n").unwrap();
        let standalone = standalone_of("solo", "[program.dup]\ncommand='y'\n");
        let msg = validate_all(&[app, standalone])
            .expect_err("duplicate refused")
            .to_string();
        assert!(
            msg.contains("dup") && msg.contains("standalone record") && msg.contains("solo"),
            "error must name the program and the standalone record: {msg}"
        );
    }

    /// 1.4: a standalone record name (== its program name by convention) must
    /// not collide with any app name; single-token addressing would be
    /// ambiguous.
    #[test]
    fn validate_all_rejects_standalone_name_equal_to_app_name() {
        let app = resolve_app(
            "gateway",
            Path::new("/opt/gateway/appkeeper.toml"),
            &toml::from_str("[program.api]\ncommand='x'\n").unwrap(),
            None,
        )
        .unwrap();
        let standalone = standalone_of("gateway", "[program.gw]\ncommand='y'\n");
        let msg = validate_all(&[app, standalone])
            .expect_err("cross-namespace collision refused")
            .to_string();
        assert!(
            msg.contains("gateway") && msg.contains("conflicts with an app"),
            "error must name the collision: {msg}"
        );
    }

    /// 1.4: distinct app/program/standalone names validate cleanly.
    #[test]
    fn validate_all_accepts_distinct_apps_and_standalone_records() {
        let app = app_of("[program.api]\ncommand='x'\n").unwrap();
        let standalone = standalone_of("worker", "[program.worker]\ncommand='y'\n");
        validate_all(&[app, standalone]).expect("distinct names are valid");
    }

    #[test]
    fn legacy_import_converts_shape() {
        let tmp = std::env::temp_dir().join(format!("ak-test-legacy-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let legacy = tmp.join("config.toml");
        std::fs::write(
            &legacy,
            "[daemon]\nlog_level = \"info\"\n\n[[program]]\nname = \"web\"\ncommand = \"python\"\nargs = [\"-m\", \"http.server\"]\nautorestart = true\n",
        )
        .unwrap();
        let imp = import_legacy(&legacy).unwrap();
        assert_eq!(imp.app_name, tmp.file_name().unwrap().to_string_lossy());
        assert!(imp.daemon_hint.contains(&"log_level".to_string()));
        let text = std::fs::read_to_string(&imp.new_file).unwrap();
        assert!(text.contains("[program.web]"));
        let raw: AppRaw = toml::from_str(&text).unwrap();
        assert!(raw.program.contains_key("web"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -- declaration rendering (add-compose-up tasks 2.1/2.2) ----------------

    /// A temp dir whose joined `bin` directory holds a fake executable, spelled
    /// as a caller PATH value.
    fn caller_path_with(tag: &str, exe_name: &str) -> (PathBuf, std::ffi::OsString) {
        let dir = std::env::temp_dir().join(format!("ak-test-render-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(exe_name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&exe, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        std::fs::write(&exe, "").unwrap();
        let path_env = std::env::join_paths(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .chain(std::iter::once(bin)),
        )
        .unwrap();
        (dir, path_env)
    }

    /// Relative work_dir is absolutized against the base directory; the
    /// absolute one is kept.
    #[test]
    fn render_declaration_absolutizes_work_dir() {
        let (dir, path_env) = caller_path_with("wd", "sleeper");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let exe = dir.join("bin").join("sleeper");
        let cmd = exe.display().to_string().replace('\\', "/");
        let text =
            format!("[program.web]\ncommand = \"{cmd}\"\nargs = [\"30\"]\nwork_dir = \"./data\"\n");
        let out = render_declaration(&text, &dir, "shop", None).unwrap();
        let raw: AppRaw = toml::from_str(&out).unwrap();
        let wd = raw.program["web"].work_dir.as_ref().unwrap();
        assert_eq!(
            wd.canonicalize().unwrap(),
            dir.join("data").canonicalize().unwrap(),
            "relative work_dir rendered against the base dir: {wd:?}"
        );

        // Absolute work_dir passes through unchanged.
        let text = format!(
            "[program.web]\ncommand = \"{}\"\nwork_dir = {:?}\n",
            cmd,
            dir.join("bin").display().to_string().replace('\\', "/")
        );
        let out = render_declaration(&text, &dir, "shop", None).unwrap();
        let raw: AppRaw = toml::from_str(&out).unwrap();
        let wd = raw.program["web"].work_dir.as_ref().unwrap();
        assert!(wd.is_absolute() && wd.ends_with("bin"), "{wd:?}");
        let _ = std::fs::remove_dir_all(&dir);
        drop(path_env);
    }

    /// A single-line command with arguments is split (existing rules) into an
    /// absolute first token plus the args array; a bare command name resolves
    /// via the caller's PATH; a path-bearing token is canonicalized.
    #[test]
    fn render_declaration_splits_command_and_resolves_bare_names() {
        let (dir, path_env) = caller_path_with("bare", "mytool");
        // Bare name + single-line args (the spec scenario shape).
        let text = "[program.web]\ncommand = \"mytool -m http.server 8000\"\n";
        let out = render_declaration(text, &dir, "shop", Some(&path_env)).unwrap();
        let raw: AppRaw = toml::from_str(&out).unwrap();
        let prog = &raw.program["web"];
        let cmd = prog.command.as_deref().unwrap();
        assert!(
            Path::new(cmd).is_absolute()
                && cmd.ends_with("mytool")
                && !cmd.contains(char::is_whitespace),
            "bare first token resolved via the caller PATH: {cmd}"
        );
        assert_eq!(
            prog.args.as_deref(),
            Some(
                &[
                    "-m".to_string(),
                    "http.server".to_string(),
                    "8000".to_string()
                ][..]
            )
        );

        // A path-bearing token is canonicalized (no PATH lookup).
        let exe = dir.join("bin").join("mytool");
        let text = format!(
            "[program.web]\ncommand = {:?}\nargs = [\"--x\"]\n",
            exe.display().to_string().replace('\\', "/")
        );
        let out = render_declaration(&text, &dir, "shop", None).unwrap();
        let raw: AppRaw = toml::from_str(&out).unwrap();
        let cmd = raw.program["web"].command.as_deref().unwrap().to_string();
        assert_eq!(
            Path::new(&cmd),
            display_absolute(exe.canonicalize().unwrap()),
            "path-bearing token canonicalized: {cmd}"
        );

        // A bare name missing from the caller PATH is a validation error.
        let err = render_declaration(
            "[program.web]\ncommand = \"definitely-not-on-path-xyz\"\n",
            &dir,
            "shop",
            Some(&path_env),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("PATH"), "{err:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unknown fields, invalid names, the reserved `all`, missing program
    /// tables and intra-declaration dependency cycles are all refused with
    /// zero side effects.
    #[test]
    fn render_declaration_rejects_invalid_inputs() {
        let dir = std::env::temp_dir().join(format!("ak-test-render-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Unknown field (deny_unknown_fields).
        let err = render_declaration(
            "[program.web]\ncommand = 'true'\nbogus = 1\n",
            &dir,
            "shop",
            None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("bogus"), "{err:#}");

        // Invalid app name.
        let err = render_declaration("[program.web]\ncommand = 'true'\n", &dir, "bad name", None)
            .unwrap_err();
        assert!(format!("{err:#}").contains("invalid"), "{err:#}");

        // Reserved keyword.
        let err =
            render_declaration("[program.web]\ncommand = 'true'\n", &dir, "all", None).unwrap_err();
        assert!(format!("{err:#}").contains("reserved"), "{err:#}");

        // No program tables.
        let err = render_declaration("[app]\ndesc = \"x\"\n", &dir, "shop", None).unwrap_err();
        assert!(format!("{err:#}").contains("no [program.*]"), "{err:#}");

        // Single-line command + explicit args are mutually exclusive.
        let err = render_declaration(
            "[program.web]\ncommand = 'run --x'\nargs = ['--y']\n",
            &dir,
            "shop",
            None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("mutually exclusive"), "{err:#}");

        // Intra-declaration dependency cycle.
        let err = render_declaration(
            "[program.a]\ncommand = 'true'\ndepends_on = ['b']\n\n[program.b]\ncommand = 'true'\ndepends_on = ['a']\n",
            &dir,
            "shop",
            None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("cycle"), "{err:#}");

        // Dependency on a program the declaration does not define.
        let err = render_declaration(
            "[program.a]\ncommand = 'true'\ndepends_on = ['ghost']\n",
            &dir,
            "shop",
            None,
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").to_lowercase().contains("ghost"),
            "{err:#}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.5: the declaration render validates the declared `[app] name`
    /// against the app name it is rendered for (the compose up request name).
    #[test]
    fn render_declaration_checks_the_declared_app_name() {
        let dir = std::env::temp_dir().join(format!("ak-test-render-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = "[app]\nname = \"shop\"\n\n[program.web]\ncommand = 'true'\n";
        let out = render_declaration(text, &dir, "shop", None).unwrap();
        assert!(out.contains("name = \"shop\""), "{out}");

        let err = render_declaration(text, &dir, "other", None).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("\"shop\""), "{msg}");
        assert!(msg.contains("\"other\""), "{msg}");
        assert!(msg.contains("must match"), "{msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2.2: the same input renders byte-identically — BTreeMap key order and
    /// the explicit work_dir make the snapshot a stable comparison baseline,
    /// and the text round-trips through `resolve_app` unchanged.
    #[test]
    fn render_declaration_is_deterministic() {
        let (dir, path_env) = caller_path_with("det", "tool");
        let text = "[program.worker]\ncommand = 'tool --x 1'\nwork_dir = '.'\n\n\
                    [program.web]\ncommand = 'tool'\nargs = ['--port', '8080']\n\
                    [app]\ndesc = 'shop'\npriority = 5\n";
        let a = render_declaration(text, &dir, "shop", Some(&path_env)).unwrap();
        let b = render_declaration(text, &dir, "shop", Some(&path_env)).unwrap();
        assert_eq!(a, b, "same input → byte-identical output");
        assert!(
            a.find("[program.web]").unwrap() < a.find("[program.worker]").unwrap(),
            "BTreeMap key order: {a}"
        );

        // Round-trip: the rendered text parses and resolves to the same
        // command/work_dir the resolution computed.
        let raw: AppRaw = toml::from_str(&a).unwrap();
        let resolved = resolve_app("shop", &dir.join("appkeeper.toml"), &raw, None).unwrap();
        let web = resolved.programs.iter().find(|p| p.name == "web").unwrap();
        assert!(Path::new(&web.command).is_absolute());
        assert_eq!(
            web.work_dir, dir,
            "undeclared work_dir pinned to the base dir"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `-e NAME=VALUE` substitution: plain `${NAME}`, `${NAME:-default}`,
    /// `$$` escaping, and the two rejections (unknown name, bad name shape).
    /// Spawn-time action placeholders are left for the run-time layer.
    #[test]
    fn substitute_declaration_vars_covers_the_syntax() {
        let mut vars = BTreeMap::new();
        vars.insert("PORT".to_string(), "8080".to_string());
        vars.insert("HOST".to_string(), "127.0.0.1".to_string());

        let out = substitute_declaration_vars("bind ${HOST}:${PORT}", &vars).unwrap();
        assert_eq!(out, "bind 127.0.0.1:8080");

        // Defaults fill in only the names that were not supplied.
        let out =
            substitute_declaration_vars("${PORT}|${MISSING:-fallback}|${PORT:-unused}", &vars)
                .unwrap();
        assert_eq!(out, "8080|fallback|8080");

        // `$$` is a literal dollar: `$${NAME}` survives for the shell.
        let out = substitute_declaration_vars("$${HOME} ${PORT}", &vars).unwrap();
        assert_eq!(out, "${HOME} 8080");

        // Spawn-time action variables stay verbatim.
        let out = substitute_declaration_vars("${program.web.pid}", &vars).unwrap();
        assert_eq!(out, "${program.web.pid}");

        // An unsupplied name stays verbatim for the shell.
        let out = substitute_declaration_vars("${NOPE}", &vars).unwrap();
        assert_eq!(out, "${NOPE}");

        // A name that is not a variable name is rejected.
        let err = substitute_declaration_vars("${1BAD}", &vars).unwrap_err();
        assert!(
            format!("{err:#}").contains("invalid variable name"),
            "{err:#}"
        );
        let err = substitute_declaration_vars("${unterminated", &vars).unwrap_err();
        assert!(format!("{err:#}").contains("unterminated"), "{err:#}");
    }

    /// The three declaration built-ins: `CURDIR` is the declaration
    /// directory, `PWD` the invoking process cwd and `USER` the caller's
    /// account name — and they come from different sources (D2). An
    /// unavailable `PWD`/`USER` is omitted, never injected as an empty string.
    #[test]
    fn declaration_builtin_vars_covers_the_three_names() {
        // The expected values carry the same separator normalization as the
        // injection (Windows turns `\` into `/`).
        fn want(p: &Path) -> String {
            let s = p.display().to_string();
            #[cfg(windows)]
            let s = s.replace('\\', "/");
            s
        }
        let dir = std::env::temp_dir().join("ak-builtin-vars-unit");
        let vars = declaration_builtin_vars(&dir);

        let want_curdir = want(&dir);
        assert_eq!(vars.get("CURDIR"), Some(&want_curdir), "CURDIR = base dir");
        let want_pwd = want(&std::env::current_dir().unwrap());
        assert_eq!(vars.get("PWD"), Some(&want_pwd), "PWD = process cwd");
        assert_ne!(
            vars.get("CURDIR"),
            vars.get("PWD"),
            "CURDIR tracks the declaration, PWD the caller"
        );
        let want_user = ["USER", "LOGNAME"]
            .iter()
            .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()));
        assert_eq!(vars.get("USER"), want_user.as_ref());

        // Unavailable values are omitted, so `${PWD}` / `${USER}` stay
        // verbatim instead of turning into a wrong path.
        let vars = declaration_builtin_vars_from(&dir, None, None);
        assert_eq!(vars.len(), 1, "only CURDIR is injected: {vars:?}");
        assert!(vars.contains_key("CURDIR"));
        let vars = declaration_builtin_vars_from(&dir, None, Some(String::new()));
        assert!(!vars.contains_key("USER"), "an empty name is not a user");
    }

    #[cfg(windows)]
    #[test]
    fn declaration_builtin_vars_strips_the_verbatim_prefix() {
        // Separators become `/` before the value reaches a TOML basic string
        // (a `\U` / `\o` sequence would be an invalid escape).
        let vars = declaration_builtin_vars(Path::new(r"\\?\C:\opt\shop"));
        assert_eq!(vars.get("CURDIR").map(String::as_str), Some("C:/opt/shop"));
        // A non-verbatim path is normalized the same way.
        let vars = declaration_builtin_vars(Path::new(r"C:\opt\shop"));
        assert_eq!(vars.get("CURDIR").map(String::as_str), Some("C:/opt/shop"));
    }

    /// The whole declaration render honours `-e` values; a `${...}` the
    /// caller did not ask to substitute survives verbatim.
    #[test]
    fn render_declaration_with_vars_reaches_every_field() {
        let (dir, path_env) = caller_path_with("vars", "tool");
        let text = "[program.web]\ncommand = 'tool'\nargs = ['--port', '${PORT}']\n\
                    work_dir = './data'\n\n[program.web.env]\nA = '${PORT}'\n";
        let mut vars = BTreeMap::new();
        vars.insert("PORT".to_string(), "9000".to_string());
        let out = render_declaration_with_vars(text, &dir, "shop", Some(&path_env), &vars).unwrap();
        let raw: AppRaw = toml::from_str(&out).unwrap();
        let web = &raw.program["web"];
        assert_eq!(
            web.args.as_deref(),
            Some(&["--port".to_string(), "9000".to_string()][..])
        );
        assert_eq!(
            web.env
                .as_ref()
                .and_then(|m| m.get("A"))
                .map(String::as_str),
            Some("9000")
        );
        assert!(
            !out.contains("${PORT}"),
            "no placeholder may survive: {out}"
        );

        // No variables: the two entry points agree, and a `${...}` the
        // caller did not ask to substitute survives verbatim (existing
        // declarations may legitimately hand `${HOME}` to a shell).
        let base = render_declaration(text, &dir, "shop", Some(&path_env)).unwrap();
        let with_empty =
            render_declaration_with_vars(text, &dir, "shop", Some(&path_env), &BTreeMap::new())
                .unwrap();
        assert_eq!(base, with_empty, "the empty `-e` path changes nothing");
        assert!(with_empty.contains("${PORT}"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `${NAME:-default}` owes its default whenever no value is passed —
    /// including when `-e` is absent altogether — and `$$` is a literal `$`
    /// on the same terms; only a default-less unknown name stays verbatim
    /// (app-registry spec: `${NAME:-default}` 在未传值时才用默认值).
    #[test]
    fn render_declaration_applies_defaults_without_e() {
        let (dir, path_env) = caller_path_with("defaults", "tool");
        let text = "[program.web]\ncommand = 'tool ${PORT:-8000}'\n\
                    work_dir = './data'\n\n[program.web.env]\n\
                    MODE = '${MODE:-dev}'\n\
                    PASSED = '${GIVEN:-fallback}'\n\
                    HOME_DIR = '${HOME}'\n\
                    PID_REF = '${program.web.pid}'\n\
                    LITERAL = '$${KEEP}'\n";
        let empty = BTreeMap::new();
        let out =
            render_declaration_with_vars(text, &dir, "shop", Some(&path_env), &empty).unwrap();
        let web = &toml::from_str::<AppRaw>(&out).unwrap().program["web"];
        assert_eq!(
            web.args.as_deref(),
            Some(&["8000".to_string()][..]),
            "{out}"
        );
        let env = web.env.as_ref().expect("env table rendered");
        for (key, want) in [
            ("MODE", "dev"),
            ("PASSED", "fallback"),
            ("HOME_DIR", "${HOME}"),
            ("PID_REF", "${program.web.pid}"),
            ("LITERAL", "${KEEP}"),
        ] {
            assert_eq!(env.get(key).map(String::as_str), Some(want), "{out}");
        }

        // A passed value still wins over the default.
        let mut vars = BTreeMap::new();
        vars.insert("PORT".to_string(), "9000".to_string());
        vars.insert("GIVEN".to_string(), "yes".to_string());
        let out = render_declaration_with_vars(text, &dir, "shop", Some(&path_env), &vars).unwrap();
        let web = &toml::from_str::<AppRaw>(&out).unwrap().program["web"];
        assert_eq!(
            web.args.as_deref(),
            Some(&["9000".to_string()][..]),
            "{out}"
        );
        assert_eq!(
            web.env
                .as_ref()
                .and_then(|m| m.get("PASSED"))
                .map(String::as_str),
            Some("yes")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// configuration: `user` resolves names and numeric uids to a full
    /// passwd identity; unknown accounts are rejected at parse time.
    #[cfg(unix)]
    #[test]
    fn user_resolves_names_and_numeric_uids() {
        let a = app_of("[program.api]\ncommand = 'x'\nuser = \"root\"\n").unwrap();
        let user = a.programs[0].user.as_ref().expect("user resolved");
        assert_eq!(user.uid, 0);
        assert_eq!(user.name, "root");
        assert!(
            user.groups.contains(&user.gid),
            "the primary gid is part of getgrouplist: {:?}",
            user.groups
        );
        assert!(!user.home.as_os_str().is_empty());

        // The numeric form resolves through getpwuid (root is uid 0).
        let b = app_of("[program.api]\ncommand = 'x'\nuser = \"0\"\n").unwrap();
        assert_eq!(b.programs[0].user.as_ref().unwrap().uid, 0);

        let msg = format!(
            "{:#}",
            app_of("[program.api]\ncommand = 'x'\nuser = \"no-such-account-xyz\"\n")
                .err()
                .unwrap()
        );
        assert!(
            msg.contains("invalid user") && msg.contains("does not exist"),
            "{msg}"
        );
    }

    /// configuration: `group` resolves independently of `user` (group-only
    /// switching) and rejects unknown groups.
    #[cfg(unix)]
    #[test]
    fn group_resolves_without_user() {
        let a = app_of("[program.api]\ncommand = 'x'\ngroup = \"root\"\n").unwrap();
        assert!(
            a.programs[0].user.is_none(),
            "group alone must not imply user"
        );
        assert_eq!(a.programs[0].group.as_ref().unwrap().gid, 0);

        let b = app_of("[program.api]\ncommand = 'x'\ngroup = \"0\"\n").unwrap();
        assert_eq!(b.programs[0].group.as_ref().unwrap().gid, 0);

        let msg = format!(
            "{:#}",
            app_of("[program.api]\ncommand = 'x'\ngroup = \"no-such-group-xyz\"\n")
                .err()
                .unwrap()
        );
        assert!(
            msg.contains("invalid group") && msg.contains("does not exist"),
            "{msg}"
        );
    }

    /// configuration: `umask` is a quoted octal string; malformed values and
    /// bare TOML integers are rejected with a repair hint.
    #[cfg(unix)]
    #[test]
    fn umask_parses_octal_strings_only() {
        let a = app_of("[program.api]\ncommand = 'x'\numask = \"0027\"\n").unwrap();
        assert_eq!(a.programs[0].umask, Some(0o027));
        let b = app_of("[program.api]\ncommand = 'x'\numask = \"0o77\"\n").unwrap();
        assert_eq!(b.programs[0].umask, Some(0o077));

        for bad in ["\"08\"", "\"1000\"", "\"\"", "\"0o\""] {
            let msg = app_of(&format!("[program.api]\ncommand = 'x'\numask = {bad}\n"))
                .err()
                .unwrap()
                .to_string();
            assert!(msg.contains("umask"), "{bad} must name umask: {msg}");
        }
        // A bare integer is a type error (TOML `0027` is not even a number).
        assert!(
            app_of("[program.api]\ncommand = 'x'\numask = 27\n").is_err(),
            "bare integer must be rejected"
        );
    }

    /// configuration: identity fields participate in the definition hash, so
    /// changing `user` alone triggers a reload/apply restart.
    #[cfg(unix)]
    #[test]
    fn identity_fields_feed_the_definition_hash() {
        let h = |text: &str| app_of(text).unwrap().programs[0].hash;
        let plain = h("[program.api]\ncommand = 'x'\n");
        let as_root = h("[program.api]\ncommand = 'x'\nuser = \"root\"\n");
        let as_root_mask = h("[program.api]\ncommand = 'x'\nuser = \"root\"\numask = \"0077\"\n");
        assert_ne!(plain, as_root, "user must change the hash");
        assert_ne!(as_root, as_root_mask, "umask must change the hash");
    }

    /// configuration: `umask` and `env` coexist — the identity environment is
    /// injected at spawn time, so parsing only carries the declared values.
    #[cfg(unix)]
    #[test]
    fn umask_coexists_with_env() {
        let a = app_of(
            "[program.api]\ncommand = 'x'\numask = \"0027\"\n\
             [program.api.env]\nHOME = \"/srv/app\"\n",
        )
        .unwrap();
        assert_eq!(a.programs[0].umask, Some(0o027));
        assert_eq!(a.programs[0].env["HOME"], "/srv/app");
    }

    /// process-management: feasibility follows the daemon's euid. The matrix
    /// is exercised against the real process identity, so the same test
    /// asserts different branches under root and non-root runs.
    #[cfg(unix)]
    #[test]
    fn identity_feasibility_tracks_the_daemon_euid() {
        let euid = unsafe { libc::geteuid() };

        // No identity knobs: always feasible; warning only when running root.
        let plain = app_of("[program.api]\ncommand = 'x'\n").unwrap();
        let warnings = check_identity_feasible(&plain).unwrap();
        assert_eq!(warnings.is_empty(), euid != 0, "{warnings:?}");

        if euid == 0 {
            // Root can switch anywhere, and the target-is-root case warns.
            let as_root = app_of("[program.api]\ncommand = 'x'\nuser = \"root\"\n").unwrap();
            let warnings = check_identity_feasible(&as_root).unwrap();
            assert!(
                warnings.iter().any(|w| w.contains("runs as root")),
                "{warnings:?}"
            );
        } else {
            // A non-root daemon can never become another user.
            let other = app_of("[program.api]\ncommand = 'x'\nuser = \"root\"\n").unwrap();
            let msg = check_identity_feasible(&other).err().unwrap().to_string();
            assert!(msg.contains("cannot switch users"), "{msg}");

            // Same user + a group it does not belong to is equally refused.
            if !process_groups().contains(&0) {
                let g = app_of("[program.api]\ncommand = 'x'\ngroup = \"root\"\n").unwrap();
                let msg = check_identity_feasible(&g).err().unwrap().to_string();
                assert!(msg.contains("not one of the daemon's groups"), "{msg}");
            }
        }
    }

    /// configuration: `log.buffer_size` merges field-wise over the three
    /// layers (program > [app] > [app-default]); unset leaves the daemon
    /// global fallback for the supervisor.
    #[test]
    fn log_buffer_size_merges_across_layers() {
        // Program layer wins; the literal inline form and the section form
        // are equivalent.
        let inline = app_of("[program.a]\ncommand='x'\nlog = { buffer_size = \"1MB\" }\n").unwrap();
        assert_eq!(inline.programs[0].log_buffer_bytes, Some(1024 * 1024));
        let section =
            app_of("[program.a]\ncommand='x'\n\n[program.a.log]\nbuffer_size = \"1MB\"\n").unwrap();
        assert_eq!(section.programs[0].log_buffer_bytes, Some(1024 * 1024));

        // Program unset -> the [app] layer applies.
        let app_layer =
            app_of("[app]\nlog = { buffer_size = \"3MB\" }\n[program.a]\ncommand='x'\n").unwrap();
        assert_eq!(
            app_layer.programs[0].log_buffer_bytes,
            Some(3 * 1024 * 1024)
        );

        // Program wins over [app]; [app] wins over [app-default].
        let both = app_of(
            "[app]\nlog = { buffer_size = \"3MB\" }\n\
             [program.a]\ncommand='x'\nlog = { buffer_size = \"1MB\" }\n",
        )
        .unwrap();
        assert_eq!(both.programs[0].log_buffer_bytes, Some(1024 * 1024));

        let raw: AppRaw = toml::from_str("[program.a]\ncommand='x'\n").unwrap();
        let defaults = AppDefaults {
            log: Some(LogOptions {
                buffer_size: Some("4MB".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let app = resolve_app(
            "demo",
            Path::new("/opt/demo/appkeeper.toml"),
            &raw,
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(app.programs[0].log_buffer_bytes, Some(4 * 1024 * 1024));

        // Field-wise merge: the program's max_size does not drop the app-level
        // buffer_size.
        let merged = app_of(
            "[app]\nlog = { buffer_size = \"3MB\" }\n\
             [program.a]\ncommand='x'\nlog = { max_size = \"10MB\" }\n",
        )
        .unwrap();
        assert_eq!(merged.programs[0].log_buffer_bytes, Some(3 * 1024 * 1024));
        assert_eq!(merged.programs[0].log_max_size, Some(10 * 1024 * 1024));

        // Nothing declared -> None (the daemon global budget is applied at
        // program construction, not baked into the resolved definition).
        let unset = app_of("[program.a]\ncommand='x'\n").unwrap();
        assert_eq!(unset.programs[0].log_buffer_bytes, None);
    }

    /// configuration: invalid `buffer_size` values are rejected at every
    /// layer that can carry them, even when a higher layer shadows the
    /// invalid value.
    #[test]
    fn invalid_log_buffer_size_layers_are_rejected() {
        for bad in ["0", "-1", "2TB", "abc", ""] {
            let program_err = format!(
                "{:#}",
                app_of(&format!(
                    "[program.a]\ncommand='x'\nlog = {{ buffer_size = \"{bad}\" }}\n"
                ))
                .err()
                .unwrap()
            );
            assert!(
                program_err.contains("buffer_size"),
                "program {bad:?}: {program_err}"
            );
            let app_err = format!(
                "{:#}",
                app_of(&format!(
                    "[app]\nlog = {{ buffer_size = \"{bad}\" }}\n[program.a]\ncommand='x'\n"
                ))
                .err()
                .unwrap()
            );
            assert!(app_err.contains("buffer_size"), "app {bad:?}: {app_err}");
            let cfg: DaemonConfig = toml::from_str(&format!(
                "[app-default]\nlog = {{ buffer_size = \"{bad}\" }}\n"
            ))
            .unwrap();
            let defaults_err = format!("{:#}", cfg.validate().unwrap_err());
            assert!(
                defaults_err.contains("buffer_size"),
                "app-default {bad:?}: {defaults_err}"
            );
        }
        // A shadowed invalid app layer is still rejected.
        let shadowed = format!(
            "{:#}",
            app_of(
                "[app]\nlog = { buffer_size = \"0\" }\n\
                 [program.a]\ncommand='x'\nlog = { buffer_size = \"1MB\" }\n"
            )
            .err()
            .unwrap()
        );
        assert!(shadowed.contains("buffer_size"), "{shadowed}");
    }

    /// configuration: the daemon key defaults to `"2MB"` (2×1024² bytes),
    /// validates its size string, and the removed line key is a targeted
    /// parse error pointing at `log_buffer_size`.
    #[test]
    fn daemon_log_buffer_size_default_and_validation() {
        let d = DaemonSettings::default();
        assert_eq!(d.log_buffer_size, "2MB");
        assert_eq!(d.log_buffer_bytes(), 2 * 1024 * 1024);

        let cfg: DaemonConfig = toml::from_str("[daemon]\nlog_buffer_size = \"4MB\"\n").unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.daemon.log_buffer_size, "4MB");
        assert_eq!(cfg.daemon.log_buffer_bytes(), 4 * 1024 * 1024);
        let bytes: DaemonConfig =
            toml::from_str("[daemon]\nlog_buffer_size = \"2097152\"\n").unwrap();
        bytes.validate().unwrap();
        assert_eq!(bytes.daemon.log_buffer_bytes(), 2 * 1024 * 1024);

        for bad in ["0", "-1", "2TB", "abc", ""] {
            let cfg: DaemonConfig =
                toml::from_str(&format!("[daemon]\nlog_buffer_size = \"{bad}\"\n")).unwrap();
            let err = format!("{:#}", cfg.validate().unwrap_err());
            assert!(err.contains("daemon.log_buffer_size"), "{bad:?}: {err}");
        }

        let old = format!(
            "{:#}",
            toml::from_str::<DaemonConfig>("[daemon]\nlog_buffer_lines = 1000\n").unwrap_err()
        );
        assert!(
            old.contains("removed") && old.contains("log_buffer_size"),
            "the removed key must name its replacement: {old}"
        );
    }
}

// ---------------------------------------------------------------------------
// tests: `config` subcommand engine (add-config-subcommand)

#[cfg(test)]
mod config_cmd_tests {
    use super::*;

    /// The key table covers exactly the 8 documented `[daemon]` keys —
    /// `host` / `port` are gone with the control-plane move, while
    /// `auth_token` returned as a CONDITIONAL key (tcp-control-endpoint 3.1)
    /// and `state_dir` joined for the persistent-state split
    /// (harden-daemon-autostart): writable, readable and deletable, with the
    /// combination/absolute-path rules enforced by whole-config validation.
    #[test]
    fn key_table_lists_all_daemon_keys() {
        let names: Vec<_> = DAEMON_KEYS.iter().map(|k| k.name).collect();
        assert_eq!(
            names,
            [
                "log_level",
                "log_dir",
                "monitor_interval",
                "socket",
                "auth_token",
                "log_buffer_size",
                "app_dir",
                "state_dir"
            ]
        );
        for removed in REMOVED_DAEMON_KEYS {
            assert!(
                !DAEMON_KEYS.iter().any(|k| k.name == removed),
                "{removed} must not be writable"
            );
            assert!(config_apply_deletes("[daemon]\n", &[removed.to_string()]).is_err());
            assert!(parse_sets(&[format!("{removed}=1")]).is_err());
            assert!(config_effective_value(None, removed).is_err());
        }
        // A removed key says what replaced it rather than "unknown key".
        let err = parse_sets(&["port=7310".to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("removed"), "{err}");
        assert!(err.contains("socket"), "{err}");
    }

    /// `socket` is a path, gated by the same rule the transport applies, so
    /// a value `config --set` accepts can never fail at bind time.
    #[test]
    fn socket_value_is_gated_by_the_transport() {
        let parse = |v: &str| (find_daemon_key("socket").unwrap().parse)(v);
        assert_eq!(
            parse("/run/appkeeper/1000/ak.sock").unwrap(),
            KeyValue::Str("/run/appkeeper/1000/ak.sock".into())
        );
        assert!(parse("").is_err(), "empty socket is rejected");
        assert!(
            parse(&format!("/tmp/{}/ak.sock", "x".repeat(200))).is_err(),
            "an over-long endpoint is rejected at write time"
        );
        // The tcp:// form parses through the same gate (tcp-control-endpoint
        // 3.3): well-formed URLs are writable, malformed ones are not.
        assert_eq!(
            parse("tcp://127.0.0.1:7310").unwrap(),
            KeyValue::Str("tcp://127.0.0.1:7310".into())
        );
        assert!(parse("tcp://127.0.0.1").is_err(), "missing port rejected");
        assert!(
            parse("tcp://127.0.0.1:99999").is_err(),
            "port range rejected"
        );
        assert!(parse("tcp://:7310").is_err(), "empty host rejected");
    }

    /// `daemon.auth_token` is a non-empty string at write time; the shape
    /// combination (tcp:// vs path) is whole-config validation's business.
    #[test]
    fn daemon_auth_token_is_a_non_empty_string() {
        let parse = |v: &str| (find_daemon_key("auth_token").unwrap().parse)(v);
        assert_eq!(parse("s3cr3t").unwrap(), KeyValue::Str("s3cr3t".into()));
        assert!(parse("").is_err(), "empty token must be rejected");
        assert!(parse("  ").is_err(), "whitespace-only token rejected");
    }

    /// tcp-control-endpoint 3.1: `auth_token` loads again — the loader
    /// accepts the key (into the typed field) instead of the dead-key
    /// rejection, on both socket shapes.
    #[test]
    fn loader_accepts_auth_token_again() {
        let tcp: DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"t1\"\n")
                .unwrap();
        assert_eq!(tcp.daemon.auth_token.as_deref(), Some("t1"));
        let path: DaemonConfig = toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        assert_eq!(path.daemon.auth_token, None, "unset stays None");
        // An empty value reads as unconfigured (the combination check would
        // reject it on tcp:// anyway).
        let empty: DaemonConfig = toml::from_str("[daemon]\nauth_token = \"\"\n").unwrap();
        assert_eq!(empty.daemon.auth_token, None);
        // host/port remain dead keys with the targeted message.
        let r: Result<DaemonConfig, _> = toml::from_str("[daemon]\nport = 7310\n");
        let msg = r.err().unwrap().to_string();
        assert!(msg.contains("removed") && msg.contains("socket"), "{msg}");
    }

    /// tcp-control-endpoint 3.2: the combination rule, branch by branch —
    /// `tcp://` without a token and a path-form socket with one are both
    /// rejected by `validate` (which load / `ak validate` / config set / get
    /// / delete all share), with messages that name the fix.
    #[test]
    fn socket_token_combination_is_validated() {
        // tcp:// + token: the one legal credential shape.
        let ok: DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"t\"\n")
                .unwrap();
        ok.validate().unwrap();
        // tcp:// + no token → rejected, names auth_token.
        let missing: DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\n").unwrap();
        let msg = missing.validate().unwrap_err().to_string();
        assert!(msg.contains("daemon.auth_token"), "{msg}");
        assert!(msg.contains("tcp://"), "{msg}");
        // tcp:// + empty token → same rejection.
        let empty: DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"\"\n")
                .unwrap();
        assert!(empty.validate().is_err());
        // Path form (explicit) + token → rejected.
        let ipc: DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\nauth_token = \"t\"\n").unwrap();
        let msg = ipc.validate().unwrap_err().to_string();
        assert!(msg.contains("auth_token"), "{msg}");
        assert!(msg.contains("tcp://"), "{msg}");
        // Default (unset) socket is path-form: a token there is rejected too.
        let def: DaemonConfig = toml::from_str("[daemon]\nauth_token = \"t\"\n").unwrap();
        assert!(def.validate().is_err());
        // Path form without a token (the default world) stays legal.
        let plain: DaemonConfig = toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        plain.validate().unwrap();
        // The standalone gate mirrors validate (shared function, task 3.2).
        assert!(auth_pair_error(true, None).is_some());
        assert!(auth_pair_error(true, Some("")).is_some());
        assert!(auth_pair_error(true, Some("  ")).is_some());
        assert!(auth_pair_error(false, Some("t")).is_some());
        assert!(auth_pair_error(true, Some("t")).is_none());
        assert!(auth_pair_error(false, None).is_none());
    }

    /// tcp-control-endpoint 3.2/3.3: the config engine rides the same
    /// combination gate. The legal repair flow is the repeatable `--set`
    /// batch (socket + token in one call, spec: 随后补写 auth_token 通过整体
    /// 校验); a token alone on a path-form config is refused, and a base that
    /// is already invalid is never touched (design D2).
    #[test]
    fn set_auth_token_follows_the_combination_rule() {
        // The legal flow: flip socket and add the token in one batch.
        let rendered = config_apply_sets(
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            &[
                (
                    "socket".to_string(),
                    KeyValue::Str("tcp://127.0.0.1:7310".into()),
                ),
                ("auth_token".to_string(), KeyValue::Str("t".into())),
            ],
        )
        .unwrap();
        assert!(rendered.contains("tcp://127.0.0.1:7310"), "{rendered}");
        assert!(rendered.contains("auth_token = \"t\""), "{rendered}");
        // A valid tcp:// base accepts updating the token.
        let rendered = config_apply_sets(
            "[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"old\"\n",
            &[("auth_token".to_string(), KeyValue::Str("new".into()))],
        )
        .unwrap();
        assert!(rendered.contains("auth_token = \"new\""), "{rendered}");
        // A token alone on a path-form config: whole-config validation
        // refuses; nothing is rendered (the caller never writes).
        let r = config_apply_sets(
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            &[("auth_token".to_string(), KeyValue::Str("t".into()))],
        );
        let msg = format!("{:#}", r.unwrap_err());
        assert!(msg.contains("auth_token"), "{msg}");
        // And the reverse: flipping to tcp:// WITHOUT the token is refused
        // too — there is no intermediate half-migrated state on disk.
        let r = config_apply_sets(
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            &[(
                "socket".to_string(),
                KeyValue::Str("tcp://127.0.0.1:7310".into()),
            )],
        );
        let msg = format!("{:#}", r.unwrap_err());
        assert!(msg.contains("auth_token"), "{msg}");
    }

    /// tcp-control-endpoint 3.3: `--delete auth_token` under a tcp:// socket
    /// makes the whole config illegal → the engine refuses (the caller would
    /// leave the file untouched, non-zero exit); on a path-form config the
    /// delete of an absent auth_token stays idempotent.
    #[test]
    fn delete_auth_token_rolls_back_on_tcp() {
        let tcp = "[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"t\"\n";
        let r = config_apply_deletes(tcp, &["auth_token".to_string()]);
        let msg = format!("{:#}", r.unwrap_err());
        assert!(msg.contains("auth_token"), "{msg}");
        // Idempotent NoChange when the key was never set (path form).
        assert_eq!(
            config_apply_deletes(
                "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
                &["auth_token".to_string()]
            )
            .unwrap(),
            DeleteOutcome::NoChange
        );
    }

    /// tcp-control-endpoint 3.3: `--get auth_token` — file value on a tcp://
    /// config, empty string when unconfigured (spec: 未配置打印空串).
    #[test]
    fn get_auth_token_value_and_empty_default() {
        assert_eq!(
            config_effective_value(None, "auth_token").unwrap(),
            "",
            "missing file → empty string, not an error"
        );
        assert_eq!(
            config_effective_value(Some("[daemon]\nsocket = \"/tmp/ak.sock\"\n"), "auth_token")
                .unwrap(),
            ""
        );
        assert_eq!(
            config_effective_value(
                Some("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"t1\"\n"),
                "auth_token"
            )
            .unwrap(),
            "t1"
        );
        // An invalid config (token on a path form) is refused, not answered.
        assert!(
            config_effective_value(Some("[daemon]\nauth_token = \"t\"\n"), "auth_token").is_err()
        );
        // Dotted form resolves too.
        assert_eq!(
            config_effective_value(
                Some("[daemon]\nsocket = \"tcp://127.0.0.1:7310\"\nauth_token = \"t1\"\n"),
                "daemon.auth_token"
            )
            .unwrap(),
            "t1"
        );
    }

    /// tcp-control-endpoint 3.3: `socket` validation covers the tcp:// parse
    /// — empty, missing port and out-of-range port are all load-time
    /// rejections that name the field.
    #[test]
    fn socket_tcp_parse_errors_are_validation_errors() {
        for (bad, frag) in [
            ("", "must not be empty"),
            ("tcp://127.0.0.1", "host:port"),
            ("tcp://127.0.0.1:99999", "1..=65535"),
            ("tcp://:7310", "host must not be empty"),
        ] {
            let cfg: DaemonConfig =
                toml::from_str(&format!("[daemon]\nsocket = {bad:?}\n")).unwrap();
            let err = cfg.validate().unwrap_err().to_string();
            assert!(
                err.contains("daemon.socket") && err.contains(frag),
                "socket {bad:?} must be rejected with {frag:?}: {err}"
            );
        }
    }

    /// `webui.auth_token` is the console's own credential: the reserved
    /// `auto` or any non-empty fixed string. Empty stays a config error —
    /// there is no unauthenticated console to fall back to.
    #[test]
    fn webui_auth_token_is_auto_or_a_non_empty_string() {
        let parse = |v: &str| (find_webui_key("auth_token").unwrap().parse)(v);
        assert_eq!(parse("s3cr3t").unwrap(), KeyValue::Str("s3cr3t".into()));
        assert_eq!(parse("auto").unwrap(), KeyValue::Str("auto".into()));
        let err = parse("").unwrap_err();
        assert!(
            err.contains("`auto`") && err.contains("non-empty"),
            "empty value names both legal forms: {err}"
        );
        assert!(WEBUI_KEYS.iter().any(|k| k.name == "auth_token"));
    }

    /// design D9: the config layer only expresses the token mode; an absent
    /// key and the reserved `auto` are both `Auto`, everything else is fixed.
    #[test]
    fn webui_token_mode_maps_unconfigured_and_auto_to_auto() {
        let mode = |text: &str| {
            toml::from_str::<DaemonConfig>(text)
                .unwrap()
                .webui_token_mode()
        };

        assert_eq!(mode("[webui]\n"), Some(WebuiTokenMode::Auto));
        assert_eq!(
            mode("[webui]\nauth_token = \"auto\"\n"),
            Some(WebuiTokenMode::Auto)
        );
        assert_eq!(
            mode("[webui]\nauth_token = \"s3cr3t\"\n"),
            Some(WebuiTokenMode::Fixed("s3cr3t".to_string()))
        );
        assert_eq!(mode("[daemon]\n"), None, "absent section = no console");
        // Validation accepts both legal forms and still rejects the empty one.
        for ok in [
            "[webui]\n",
            "[webui]\nauth_token = \"auto\"\n",
            "[webui]\nauth_token = \"x\"\n",
        ] {
            let cfg: DaemonConfig = toml::from_str(ok).unwrap();
            assert!(cfg.validate().is_ok(), "{ok:?} must validate");
        }
        let empty: DaemonConfig = toml::from_str("[webui]\nauth_token = \"\"\n").unwrap();
        let err = empty.validate().unwrap_err().to_string();
        assert!(
            err.contains("webui.auth_token") && err.contains("`auto`"),
            "empty token is rejected and names both legal forms: {err}"
        );
        assert_eq!(WebuiTokenMode::Auto.as_str(), "auto");
        assert_eq!(
            WebuiTokenMode::Fixed("x".into()).as_str(),
            "token",
            "a fixed token reports the conventional `token` auth name"
        );
    }

    /// Every key accepts legal values and rejects type violations (task 4.3).
    #[test]
    fn key_parsers_accept_legal_and_reject_illegal() {
        let parse = |k: &str, v: &str| {
            let key = find_daemon_key(k).unwrap_or_else(|| panic!("{k} must be known"));
            (key.parse)(v)
        };
        // log_level: enum only.
        for v in ["trace", "debug", "info", "warn", "error"] {
            assert_eq!(parse("log_level", v).unwrap(), KeyValue::Str(v.into()));
        }
        assert!(parse("log_level", "verbose").is_err());
        assert!(parse("log_level", "INFO").is_err());
        // monitor_interval: positive float.
        assert_eq!(
            parse("monitor_interval", "0.5").unwrap(),
            KeyValue::Float(0.5)
        );
        assert_eq!(
            parse("monitor_interval", "60").unwrap(),
            KeyValue::Float(60.0)
        );
        for bad in ["abc", "0", "-1", "", "-0.5"] {
            assert!(
                parse("monitor_interval", bad).is_err(),
                "monitor_interval {bad:?} must be rejected"
            );
        }
        // log_buffer_size: a size string whose bytes are > 0; the string is
        // kept verbatim for config --get / template echo.
        for ok in ["2MB", "4MB", "512KB", "1GB", "2097152", " 1MB "] {
            assert!(
                matches!(parse("log_buffer_size", ok).unwrap(), KeyValue::Str(_)),
                "log_buffer_size {ok:?} must be accepted as a size string"
            );
        }
        for bad in ["0", "-1", "2TB", "abc", "", "1.5MB"] {
            assert!(
                parse("log_buffer_size", bad).is_err(),
                "log_buffer_size {bad:?} must be rejected"
            );
        }
        // Strings accept anything.
        for k in ["log_dir", "app_dir"] {
            assert_eq!(
                parse(k, "anything").unwrap(),
                KeyValue::Str("anything".into())
            );
            assert_eq!(parse(k, "").unwrap(), KeyValue::Str(String::new()));
        }
    }

    /// Effective values are typed off DaemonSettings, so file values and the
    /// built-in defaults render identically (design D3, no copied literals).
    #[test]
    fn effective_value_file_priority_and_default_fallback() {
        // Missing file == all defaults (spec: 文件缺失全默认).
        assert_eq!(
            config_effective_value(None, "socket").unwrap(),
            DaemonSettings::default()
                .socket
                .to_string_lossy()
                .into_owned(),
            "socket falls back to the uid/user-derived default path"
        );
        assert_eq!(
            config_effective_value(None, "log_dir").unwrap(),
            DaemonSettings::default()
                .log_dir
                .to_string_lossy()
                .into_owned()
        );
        assert_eq!(
            config_effective_value(None, "monitor_interval").unwrap(),
            "1.0"
        );
        // File value wins.
        let text = "[daemon]\nsocket = \"/tmp/ak-test.sock\"\n";
        assert_eq!(
            config_effective_value(Some(text), "socket").unwrap(),
            "/tmp/ak-test.sock"
        );
        // Unset key in an existing file still falls back to the default
        // (spec: 回退内置默认).
        assert_eq!(
            config_effective_value(Some(text), "log_buffer_size").unwrap(),
            "2MB"
        );
        // The removed keys are rejected with an explanation, not as unknowns.
        for removed in REMOVED_DAEMON_KEYS {
            let err = config_effective_value(None, removed)
                .unwrap_err()
                .to_string();
            assert!(err.contains("removed"), "{removed}: {err}");
        }
        // Unknown key is rejected; an invalid file is rejected.
        assert!(config_effective_value(None, "foo").is_err());
        assert!(config_effective_value(None, "webui").is_err());
        assert!(config_effective_value(Some("bogus_field = 1"), "socket").is_err());
        assert!(config_effective_value(Some("[daemon]\nlog_dir = \"rel\"\n"), "socket").is_err());
    }

    /// --set keeps untouched keys' order, values and comments byte-for-byte;
    /// the touched key's same-line trailing comment survives too.
    #[test]
    fn set_preserves_untouched_comments_and_order() {
        let base = "\
# header comment
[daemon]
# first key
log_level = \"info\"
log_buffer_size = \"2MB\"          # custom order + trailing note
# the socket comment
socket = \"/tmp/old.sock\" # trailing
app_dir = \"apps\"

[app-default]
autostart = true
";
        let rendered = config_apply_sets(
            base,
            &[("socket".to_string(), KeyValue::Str("/tmp/new.sock".into()))],
        )
        .unwrap();
        // The result must still be a valid config.
        load_daemon_text(&rendered).unwrap();
        // Untouched content is byte-identical.
        for snippet in [
            "# header comment",
            "# first key",
            "log_level = \"info\"",
            "log_buffer_size = \"2MB\"          # custom order + trailing note",
            "# the socket comment",
            "app_dir = \"apps\"",
            "[app-default]",
            "autostart = true",
        ] {
            assert!(
                rendered.contains(snippet),
                "lost {snippet:?} in:\n{rendered}"
            );
        }
        // The value changed; the key's own trailing comment survives.
        assert!(
            rendered.contains("socket = \"/tmp/new.sock\" # trailing"),
            "{rendered}"
        );
        assert!(!rendered.contains("/tmp/old.sock"), "{rendered}");
        // Re-read: the new value is effective.
        assert_eq!(
            config_effective_value(Some(&rendered), "socket").unwrap(),
            "/tmp/new.sock"
        );
    }

    /// --set that would make the whole config invalid renders an error and
    /// the caller never writes (spec: 校验失败回滚不落盘).
    #[test]
    fn set_rejects_configs_that_fail_whole_validation() {
        let base = "[daemon]\nsocket = \"/tmp/ak.sock\"\n";
        // log_dir parses as a string but violates the absolute-path rule.
        let r = config_apply_sets(
            base,
            &[("log_dir".to_string(), KeyValue::Str("relative/logs".into()))],
        );
        assert!(r.is_err(), "invalid whole config must be rejected");
        // The base itself was invalid → refuse to touch (design D2).
        assert!(
            config_apply_sets(
                "bogus_field = 1",
                &[("app_dir".to_string(), KeyValue::Str("x".into()))],
            )
            .is_err()
        );
    }

    /// --set creates the [daemon] table when missing; dotted-key style
    /// configs are handled like tables.
    #[test]
    fn set_creates_missing_daemon_table_and_handles_dotted_style() {
        let rendered = config_apply_sets(
            "\n[app-default]\nautostart = true\n",
            &[("app_dir".to_string(), KeyValue::Str("apps".into()))],
        )
        .unwrap();
        assert_eq!(
            config_effective_value(Some(&rendered), "app_dir").unwrap(),
            "apps"
        );
        // Dotted style.
        let dotted = "daemon.app_dir = \"a\"\n";
        let rendered = config_apply_sets(
            dotted,
            &[("app_dir".to_string(), KeyValue::Str("b".into()))],
        )
        .unwrap();
        assert_eq!(
            config_effective_value(Some(&rendered), "app_dir").unwrap(),
            "b"
        );
    }

    /// parse_sets validates every pair up front (all-or-nothing).
    #[test]
    fn parse_sets_is_all_or_nothing() {
        let pairs = vec!["log_buffer_size=4MB".to_string(), "foo=1".to_string()];
        assert!(parse_sets(&pairs).is_err(), "unknown key rejects the batch");
        let pairs = vec!["log_buffer_size".to_string()];
        assert!(parse_sets(&pairs).is_err(), "missing '=' is rejected");
        let pairs = vec![
            "socket=/tmp/a.sock".to_string(),
            "log_level=debug".to_string(),
        ];
        let out = parse_sets(&pairs).unwrap();
        assert_eq!(out[0].0, "socket");
        assert_eq!(out[1].1, KeyValue::Str("debug".into()));
    }

    /// --delete removes the key (comment attached to the key goes with it),
    /// keeps everything else, and the deleted key falls back to its default.
    #[test]
    fn delete_removes_key_and_falls_back_to_default() {
        // The comment sits above `socket`, so it goes with it (a comment
        // attached to a key is that key's decor); `log_buffer_size` keeps
        // its own comment and must survive.
        let base = "\
[daemon]
socket = \"/tmp/old.sock\"
log_buffer_size = \"2MB\"   # kept note
";
        let rendered = match config_apply_deletes(base, &["socket".to_string()]).unwrap() {
            DeleteOutcome::Changed(t) => t,
            other => panic!("expected Changed, got {other:?}"),
        };
        for snippet in ["# kept note"] {
            assert!(
                rendered.contains(snippet),
                "lost {snippet:?} in:\n{rendered}"
            );
        }
        assert!(!rendered.contains("/tmp/old.sock"), "{rendered}");
        assert_eq!(
            config_effective_value(Some(&rendered), "socket").unwrap(),
            DaemonSettings::default()
                .socket
                .to_string_lossy()
                .into_owned(),
            "deleted key falls back to the built-in default"
        );
        load_daemon_text(&rendered).unwrap();
    }

    /// Deleting an absent key is an idempotent NoChange (file untouched).
    #[test]
    fn delete_absent_key_is_idempotent() {
        let base = "[daemon]\nsocket = \"/tmp/ak.sock\"\n";
        assert_eq!(
            config_apply_deletes(base, &["log_dir".to_string()]).unwrap(),
            DeleteOutcome::NoChange
        );
        // No [daemon] table at all: still a NoChange.
        assert_eq!(
            config_apply_deletes("[app-default]\nautostart = true\n", &["socket".to_string()])
                .unwrap(),
            DeleteOutcome::NoChange
        );
        // Deleting an absent `socket` is idempotent (spec: 目标不存在幂等成功).
        assert_eq!(
            config_apply_deletes("[daemon]\nlog_dir = \"/tmp/l\"\n", &["socket".to_string()])
                .unwrap(),
            DeleteOutcome::NoChange
        );
    }

    /// Delete targets resolve through the whitelist; unknown keys/tables are
    /// rejected (spec: 未知键/未知表拒绝). The presence-based `[webui]`
    /// section deletes as a whole with its bare table name.
    #[test]
    fn delete_resolves_paths_and_rejects_unknowns() {
        // Bare key ≡ daemon.socket.
        let rendered = match config_apply_deletes(
            "[daemon]\nsocket = \"/tmp/a.sock\"\n",
            &["socket".to_string()],
        )
        .unwrap()
        {
            DeleteOutcome::Changed(t) => t,
            other => panic!("expected Changed, got {other:?}"),
        };
        assert!(!rendered.contains("/tmp/a.sock"), "{rendered}");
        // Explicit dotted form works too.
        let r = config_apply_deletes(
            "[daemon]\nsocket = \"/tmp/a.sock\"\n",
            &["daemon.socket".to_string()],
        );
        assert!(matches!(r, Ok(DeleteOutcome::Changed(_))), "{r:?}");
        // A removed key is rejected with an explanation, not treated as
        // unknown or silently ignored.
        for removed in REMOVED_DAEMON_KEYS {
            let r = config_apply_deletes("[daemon]\n", &[removed.to_string()]);
            let err = format!("{:#}", r.unwrap_err());
            assert!(err.contains("removed"), "{removed}: {err}");
        }
        // `--delete webui` removes the whole [webui] section (console off).
        let base = "[daemon]\nsocket = \"/tmp/a.sock\"\n\n[webui]\n# console note\nlisten = \"127.0.0.1:9877\"\n";
        let rendered = match config_apply_deletes(base, &["webui".to_string()]).unwrap() {
            DeleteOutcome::Changed(t) => t,
            other => panic!("expected Changed, got {other:?}"),
        };
        assert!(
            !rendered.contains("webui") && !rendered.contains("listen"),
            "{rendered}"
        );
        assert!(
            rendered.contains("socket = \"/tmp/a.sock\""),
            "untouched [daemon] kept: {rendered}"
        );
        assert!(
            !rendered.contains("# console note"),
            "the section's comments go with it: {rendered}"
        );
        // Idempotent when the section is absent.
        assert_eq!(
            config_apply_deletes("[daemon]\n", &["webui".to_string()]).unwrap(),
            DeleteOutcome::NoChange
        );
        // Unknown leaf, unknown table, bare table name, deeper path.
        for bad in [
            "foo",
            "webui.theme",
            "webui.listen.x",
            "daemon",
            "daemon.socket.x",
            "daemon.foo",
        ] {
            let r = config_apply_deletes("[daemon]\n", &[bad.to_string()]);
            assert!(r.is_err(), "{bad:?} must be rejected");
        }
        // Rejected batches leave nothing half-done (all-or-nothing).
        let pairs = vec!["socket".to_string(), "foo".to_string()];
        let r = config_apply_deletes("[daemon]\n", &pairs);
        assert!(r.is_err(), "one unknown key rejects the whole batch");
        // An invalid base file is refused before anything is removed.
        assert!(config_apply_deletes("bogus = 1", &["socket".to_string()]).is_err());
    }

    /// --delete is repeatable: one call removes several targets (bare and
    /// dotted forms mixed) and the dotted-key file style (an inline table)
    /// is handled too; untouched keys survive byte-for-byte.
    #[test]
    fn delete_multiple_targets_in_one_call() {
        // Table style, mixed bare + dotted targets.
        let base = "\
[daemon]
# socket note
socket = \"/tmp/old.sock\"
app_dir = \"apps\"
log_buffer_size = \"2MB\"
";
        let rendered =
            match config_apply_deletes(base, &["socket".to_string(), "daemon.app_dir".to_string()])
            {
                Ok(DeleteOutcome::Changed(t)) => t,
                other => panic!("expected Changed, got {other:?}"),
            };
        assert!(!rendered.contains("/tmp/old.sock"), "{rendered}");
        assert!(!rendered.contains("app_dir"), "{rendered}");
        assert!(
            rendered.contains("log_buffer_size = \"2MB\""),
            "the untouched key survives: {rendered}"
        );
        load_daemon_text(&rendered).unwrap();

        // Dotted-key style (parses as an inline table): both targets go.
        let dotted = "daemon.socket = \"/tmp/old.sock\"\ndaemon.app_dir = \"apps\"\n";
        let rendered =
            match config_apply_deletes(dotted, &["socket".to_string(), "app_dir".to_string()]) {
                Ok(DeleteOutcome::Changed(t)) => t,
                other => panic!("expected Changed, got {other:?}"),
            };
        assert!(
            !rendered.contains("/tmp/old.sock") && !rendered.contains("app_dir"),
            "{rendered}"
        );
        load_daemon_text(&rendered).unwrap();
    }

    /// The init template loads as a valid daemon config whose values equal
    /// the built-in defaults (task 3.1; design D5/D3 single source).
    #[test]
    fn init_template_renders_defaults_and_loads() {
        let text = render_init_template();
        let cfg: DaemonConfig = toml::from_str(&text).expect("template must parse");
        cfg.validate().expect("template must validate");
        let d = DaemonSettings::default();
        assert_eq!(cfg.daemon.log_level, d.log_level);
        assert_eq!(cfg.daemon.log_dir, d.log_dir);
        assert_eq!(cfg.daemon.monitor_interval, d.monitor_interval);
        assert_eq!(cfg.daemon.socket, d.socket);
        assert_eq!(cfg.daemon.log_buffer_size, d.log_buffer_size);
        assert_eq!(cfg.daemon.log_buffer_size, "2MB");
        assert!(text.contains("log_buffer_size = \"2MB\""), "{text}");
        assert!(
            !text.contains("log_buffer_lines"),
            "the removed line key must not appear in the template:\n{text}"
        );
        assert_eq!(cfg.daemon.app_dir, d.app_dir);
        // harden-daemon-autostart 2.2: state_dir is documented as a COMMENTED
        // line (unset = derived from $STATE_DIRECTORY / the platform State
        // default) and the loaded template keeps it unconfigured.
        assert!(
            text.contains("# state_dir = \"/var/lib/appkeeper/state\""),
            "the template documents state_dir: {text}"
        );
        assert_eq!(cfg.daemon.state_dir, None);
        // The template guides the out-of-the-box experience with an explicit
        // restart = "always" in [app-default] (configuration spec).
        let app_default = cfg.app_default.as_ref().expect("[app-default] rendered");
        assert_eq!(app_default.restart, Some(RestartPolicy::Always));
        // Comments survive the round-trip (init is the first-contact docs).
        assert!(text.contains("[app-default]"));
        assert!(text.contains("restart = \"always\""));
        assert!(
            text.contains("socket = "),
            "socket is documented in the template"
        );
        for removed in REMOVED_DAEMON_KEYS {
            assert!(
                !text.contains(&format!("{removed} =")),
                "{removed} must not appear as a live key in the template"
            );
        }
        // tcp-control-endpoint 3.4: auth_token is back as a COMMENTED line
        // with the shape note (only tcp:// applies; path form rejects it),
        // and the removed host/port appear nowhere at all.
        assert!(
            text.contains("# auth_token = \"change-me\""),
            "auth_token must be present as a commented line:\n{text}"
        );
        assert!(
            text.contains("ONLY for the tcp:// form"),
            "the template must say the token belongs to the tcp:// form"
        );
        assert!(
            text.contains("validation error"),
            "the template must warn that a path form rejects the key"
        );
        for removed in ["host", "port"] {
            assert!(
                !text.contains(&format!("{removed} =")),
                "{removed} must not appear as a config key in the template (comment or not): \
                 occurrences of the word inside a tcp:// URL example are fine"
            );
        }
        assert!(text.contains("app_dir = \"app.d\""));
        assert!(
            text.contains("resolves against the directory of THIS config file"),
            "app_dir relative-resolution note present"
        );
    }

    /// config --init creates the config + app dir + sample; a re-init on an
    /// existing config is refused by the caller; a missing sample is written
    /// but an existing one is kept untouched (spec: 重复 init 幂等安全).
    #[test]
    fn init_creates_workspace_and_skips_existing_sample() {
        let tmp = std::env::temp_dir().join(format!("ak-test-cfg-init-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cfg_path = tmp.join("conf").join("daemon.toml"); // nested parents
        let rep = config_init(&cfg_path).unwrap();
        assert!(cfg_path.is_file());
        let d = DaemonSettings::default();
        let want_app_dir = resolve_path(&d.app_dir, cfg_path.parent().unwrap());
        assert_eq!(
            rep.app_dir, want_app_dir,
            "app_dir resolves like the daemon"
        );
        assert!(rep.app_dir.is_dir());
        assert!(rep.sample_created);
        let sample = tmp.join("conf/app.d/example.toml.sample");
        assert_eq!(rep.sample_file, sample);
        assert!(sample.is_file());
        let sample_text = std::fs::read_to_string(&sample).unwrap();
        assert!(sample_text.contains("[program.main]"), "{sample_text}");
        // Second run (config file deleted, sample kept): sample untouched.
        std::fs::remove_file(&cfg_path).unwrap();
        let rep2 = config_init(&cfg_path).unwrap();
        assert!(!rep2.sample_created, "existing sample is skipped");
        assert_eq!(
            std::fs::read_to_string(&sample).unwrap(),
            sample_text,
            "the sample was not rewritten"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 1.4: the sample gives `name` / `desc` comments in that order, notes
    /// that `name` must equal the record file name, and contains neither the
    /// old `description` key nor `id`.
    #[test]
    fn app_example_sample_shows_name_and_desc_only() {
        let pos = |key: &str| {
            APP_EXAMPLE_SAMPLE
                .find(&format!("# {key} ="))
                .unwrap_or_else(|| panic!("sample lacks the `{key}` example"))
        };
        assert!(pos("name") < pos("desc"), "name precedes desc");
        assert!(
            APP_EXAMPLE_SAMPLE.contains("must equal the record file name"),
            "name note present"
        );
        assert!(
            !APP_EXAMPLE_SAMPLE.contains("description"),
            "the old key must not appear in the sample"
        );
        assert!(
            !APP_EXAMPLE_SAMPLE.contains("# id ="),
            "the removed id must not appear in the sample"
        );
    }

    /// The `.sample` suffix keeps the example template out of the registry
    /// scan (task 3.3): a directory holding only the sample lists no apps.
    #[test]
    fn sample_suffix_is_ignored_by_registry_scan() {
        let tmp = std::env::temp_dir().join(format!("ak-test-cfg-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cfg_path = tmp.join("daemon.toml");
        let rep = config_init(&cfg_path).unwrap();
        let (config, _) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        // Point the scan at the init-produced app_dir.
        let mut config = config;
        config.daemon.app_dir = rep.app_dir.clone();
        let listed = crate::registry::list(&config, cfg_path.parent().unwrap()).unwrap();
        assert!(
            listed.is_empty(),
            "example.toml.sample must not be scanned as an app: {listed:?}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The init template renders string values through toml_edit, so a
    /// Windows-style default log_dir (backslashes) round-trips as a valid
    /// TOML basic string (task 5.3: platform-different defaults render
    /// correctly; verifiable cross-platform without a Windows toolchain).
    #[test]
    fn init_template_escapes_windows_style_paths() {
        let win_path = r"C:\Users\x\AppData\Local\Temp\appkeeper\logs";
        let rendered = toml_edit::Value::from(win_path.to_string()).to_string();
        let doc: toml_edit::DocumentMut = format!("[daemon]\nlog_dir = {rendered}\n")
            .parse()
            .expect("the escaped path must be valid TOML");
        assert_eq!(doc["daemon"]["log_dir"].as_str(), Some(win_path));
    }

    /// Atomic write: an invalid payload never reaches the target and leaves
    /// no temp file behind (design D4).
    #[test]
    fn atomic_write_rejects_invalid_and_leaves_no_tmp() {
        let tmp = std::env::temp_dir().join(format!("ak-test-cfg-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let cfg_path = tmp.join("daemon.toml");
        std::fs::write(&cfg_path, "[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();

        let bad = "[daemon]\nsocket = \"/tmp/ak.sock\"\nbogus_field = 2\n";
        let r = atomic_write_daemon_config(&cfg_path, bad);
        assert!(r.is_err(), "invalid payload must be rejected");
        assert_eq!(
            std::fs::read_to_string(&cfg_path).unwrap(),
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            "the target was not modified"
        );
        assert!(
            !tmp.join("daemon.toml.tmp").exists(),
            "no temp file left behind"
        );

        // A valid payload replaces the target and cleans up the temp file.
        atomic_write_daemon_config(&cfg_path, "[daemon]\nsocket = \"/tmp/new.sock\"\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&cfg_path).unwrap(),
            "[daemon]\nsocket = \"/tmp/new.sock\"\n"
        );
        assert!(!tmp.join("daemon.toml.tmp").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -- [webui] section (config-driven-webui, tasks 1.1/1.2/1.3) -------------

    /// The `[webui]` section is presence-based: absent = None, present with
    /// only a comment/empty body = default listen; unknown keys are rejected
    /// at parse time; an illegal listen fails whole-config validation.
    #[test]
    fn webui_section_parse_and_validate() {
        // No section: disabled.
        let none: DaemonConfig = toml::from_str("[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        assert!(none.webui.is_none());
        assert_eq!(none.webui_listen(), None);
        assert!(none.validate().is_ok());
        // Empty section (bare header): enabled with the default listen.
        let empty: DaemonConfig = toml::from_str("[webui]\n").unwrap();
        assert_eq!(empty.webui.as_ref().unwrap().listen, DEFAULT_WEBUI_LISTEN);
        // Explicit value round-trips.
        let explicit: DaemonConfig =
            toml::from_str("[webui]\nlisten = \"0.0.0.0:8080\"\n").unwrap();
        assert_eq!(explicit.webui_listen(), Some("0.0.0.0:8080"));
        assert!(explicit.validate().is_ok());
        // Unknown keys inside the section are rejected (deny_unknown_fields).
        let r: Result<DaemonConfig, _> = toml::from_str("[webui]\nauth = true\n");
        assert!(r.is_err(), "unknown [webui] key must be rejected");
        // Illegal listen values fail validation and name the field.
        for bad in [
            "9877",
            "",
            " ",
            ":9877",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "127.0.0.1:x",
        ] {
            let cfg: DaemonConfig =
                toml::from_str(&format!("[webui]\nlisten = \"{bad}\"\n")).unwrap();
            let err = cfg.validate().unwrap_err().to_string();
            assert!(
                err.contains("webui.listen"),
                "illegal listen {bad:?} must name the field: {err}"
            );
        }
        // The shared gate accepts host:port forms (ipv6 bracket host too).
        for ok in ["127.0.0.1:9877", "0.0.0.0:80", "[::1]:9877", "localhost:1"] {
            assert!(validate_listen_addr(ok).is_ok(), "{ok:?} must be accepted");
        }
    }

    /// `--get webui.listen`: the built-in default answers when the file or the
    /// section is missing; the file value wins when configured.
    #[test]
    fn get_webui_listen_falls_back_to_default() {
        // Missing file → default.
        assert_eq!(
            config_effective_value(None, "webui.listen").unwrap(),
            "127.0.0.1:9877"
        );
        // Existing file without the section → default (console off, but the
        // key still answers with its default).
        assert_eq!(
            config_effective_value(
                Some("[daemon]\nsocket = \"/tmp/ak.sock\"\n"),
                "webui.listen"
            )
            .unwrap(),
            "127.0.0.1:9877"
        );
        // Section present → its value.
        assert_eq!(
            config_effective_value(Some("[webui]\nlisten = \"0.0.0.0:8080\"\n"), "webui.listen")
                .unwrap(),
            "0.0.0.0:8080"
        );
        // Unknown [webui] leaf / bare table name are rejected for --get.
        assert!(config_effective_value(None, "webui.theme").is_err());
        assert!(config_effective_value(None, "webui").is_err());
        // daemon.<leaf> dotted form works for --get too.
        assert_eq!(
            config_effective_value(
                Some("[daemon]\nsocket = \"/tmp/ak.sock\"\n"),
                "daemon.socket"
            )
            .unwrap(),
            "/tmp/ak.sock"
        );
    }

    /// `--get webui.auth_token`: the effective value is the reserved `auto`
    /// when the section exists without the key, `auto` when explicitly set,
    /// and the fixed value otherwise. `--get` never rewrites the file.
    #[test]
    fn get_webui_auth_token_reports_auto_when_unconfigured() {
        // Section present, key absent → effective `auto`.
        assert_eq!(
            config_effective_value(
                Some("[webui]\nlisten = \"127.0.0.1:1\"\n"),
                "webui.auth_token"
            )
            .unwrap(),
            "auto"
        );
        // Explicit `auto` prints the same reserved value.
        assert_eq!(
            config_effective_value(Some("[webui]\nauth_token = \"auto\"\n"), "webui.auth_token")
                .unwrap(),
            "auto"
        );
        // A fixed token is reported verbatim.
        assert_eq!(
            config_effective_value(
                Some("[webui]\nauth_token = \"s3cr3t\"\n"),
                "webui.auth_token"
            )
            .unwrap(),
            "s3cr3t"
        );
        // Missing file: the key still answers with its effective default.
        assert_eq!(
            config_effective_value(None, "webui.auth_token").unwrap(),
            "auto"
        );
    }

    /// `--set webui.listen` writes into the `[webui]` section, creating it
    /// when missing (写入即开启); an illegal value is rejected by the parser
    /// before anything is written, and an existing section keeps its comments.
    #[test]
    fn set_webui_listen_creates_section_and_validates() {
        // Creates the section on a config without one.
        let rendered = config_apply_sets(
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            &[(
                "webui.listen".to_string(),
                KeyValue::Str("127.0.0.1:9877".into()),
            )],
        )
        .unwrap();
        assert!(rendered.contains("[webui]"), "section created: {rendered}");
        assert!(
            rendered.contains("listen = \"127.0.0.1:9877\""),
            "{rendered}"
        );
        load_daemon_text(&rendered).unwrap();
        assert_eq!(
            config_effective_value(Some(&rendered), "webui.listen").unwrap(),
            "127.0.0.1:9877"
        );
        // Existing section: only the value node changes, comments survive.
        let base = "[webui]\n# console note\nlisten = \"127.0.0.1:1\" # trailing\n";
        let rendered = config_apply_sets(
            base,
            &[(
                "webui.listen".to_string(),
                KeyValue::Str("0.0.0.0:9".into()),
            )],
        )
        .unwrap();
        assert!(rendered.contains("# console note"), "{rendered}");
        assert!(
            rendered.contains("listen = \"0.0.0.0:9\" # trailing"),
            "{rendered}"
        );
        // The daemon table is untouched.
        let rendered = config_apply_sets(
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            &[
                ("app_dir".to_string(), KeyValue::Str("apps".into())),
                (
                    "webui.listen".to_string(),
                    KeyValue::Str("127.0.0.1:9877".into()),
                ),
            ],
        )
        .unwrap();
        assert!(
            rendered.contains("app_dir = \"apps\"") && rendered.contains("[webui]"),
            "{rendered}"
        );
        // parse_sets routes the webui key through the strong-typed parser.
        let parsed = parse_sets(&["webui.listen=9877".to_string()]).is_err();
        assert!(parsed, "a host-less listen is rejected at parse time");
        let parsed = parse_sets(&["webui.listen=".to_string()]).is_err();
        assert!(parsed, "an empty listen is rejected at parse time");
        let parsed = parse_sets(&["webui.listen=127.0.0.1:9877".to_string()]).unwrap();
        assert_eq!(parsed[0].0, "webui.listen");
        // Unknown keys under the section are rejected.
        assert!(parse_sets(&["webui.theme=dark".to_string()]).is_err());
        // Surrounding whitespace would pass a trim-based check but fail the
        // later TcpListener::bind — rejected at both gates.
        assert!(parse_sets(&["webui.listen= 127.0.0.1:9877".to_string()]).is_err());
        assert!(load_daemon_text("[daemon]\n[webui]\nlisten = \" 127.0.0.1:9877\"\n").is_err());
    }

    /// `--delete webui.listen` removes the leaf; the section (if otherwise
    /// empty) means "enabled with the default listen" — the off switch is the
    /// whole-table delete, so this asserts the leaf path keeps that semantics.
    #[test]
    fn delete_webui_listen_leaf() {
        let base = "[webui]\n# note\nlisten = \"127.0.0.1:9877\"\n";
        let rendered = match config_apply_deletes(base, &["webui.listen".to_string()]).unwrap() {
            DeleteOutcome::Changed(t) => t,
            other => panic!("expected Changed, got {other:?}"),
        };
        assert!(!rendered.contains("127.0.0.1:9877"), "{rendered}");
        // The empty section still parses (presence = enabled, default listen).
        let cfg: DaemonConfig = toml::from_str(&rendered).unwrap();
        assert!(cfg.webui.is_some());
        assert_eq!(cfg.webui_listen(), Some(DEFAULT_WEBUI_LISTEN));
        // Dotted-key style file.
        let dotted = "webui.listen = \"127.0.0.1:1\"\n";
        let rendered = match config_apply_deletes(dotted, &["webui.listen".to_string()]).unwrap() {
            DeleteOutcome::Changed(t) => t,
            other => panic!("expected Changed, got {other:?}"),
        };
        assert!(!rendered.contains("webui"), "{rendered}");
    }

    /// The `--init` template does not render the `[webui]` section (task 1.3:
    /// the console stays off by default); the product loads clean and parses
    /// with no webui section.
    #[test]
    fn init_template_has_no_webui_section() {
        let text = render_init_template();
        let cfg: DaemonConfig = toml::from_str(&text).expect("template must parse");
        cfg.validate().expect("template must validate");
        assert!(cfg.webui.is_none(), "init must not enable the console");
        assert!(
            !text.contains("[webui]\n"),
            "no rendered [webui] section in the template:\n{text}"
        );
        // The opt-in hint is present (first-contact discoverability).
        assert!(text.contains("[webui]"), "the template explains the opt-in");
        // config --init over the real filesystem loads with no webui section.
        let tmp =
            std::env::temp_dir().join(format!("ak-test-cfg-init-webui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cfg_path = tmp.join("daemon.toml");
        config_init(&cfg_path).unwrap();
        let (loaded, existed) = DaemonConfig::load_or_default(&cfg_path).unwrap();
        assert!(existed && loaded.webui.is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -- foreground run (add-foreground-run) ---------------------------------

    fn fg_temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ak-fg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn shell_command() -> &'static str {
        if cfg!(windows) { "cmd" } else { "sh" }
    }

    /// `ak dev` without `-c` reads no daemon config at all.
    #[test]
    fn foreground_defaults_none_without_explicit_config() {
        assert!(load_foreground_defaults(None).unwrap().is_none());
    }

    /// An explicit `-c` contributes only `[app-default]`; a relative
    /// `log_dir` (which the daemon config would reject) is irrelevant here.
    #[test]
    fn foreground_defaults_ignore_daemon_only_keys() {
        let dir = fg_temp("defaults");
        let cfg = dir.join("daemon.toml");
        std::fs::write(
            &cfg,
            "[daemon]\nlog_dir = \"relative\"\n\n[app-default]\nrestart = \"always\"\nstartsecs = 0.5\n",
        )
        .unwrap();
        let defaults = load_foreground_defaults(Some(&cfg))
            .expect("relative log_dir must not reject a foreground run")
            .expect("app-default present");
        assert_eq!(defaults.restart, Some(RestartPolicy::Always));
        assert_eq!(defaults.startsecs, Some(0.5));
        // The daemon path still rejects the same file, proving the gate is
        // foreground-specific rather than a validation loosening.
        assert!(DaemonConfig::load_or_default(&cfg).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The foreground entry name is the declared `[app] name`, regardless of
    /// the directory name; the directory is only a fallback.
    #[test]
    fn dev_entry_name_prefers_declared_and_never_compares_directory() {
        let base = Path::new("/tmp/shop-dev");
        assert_eq!(dev_entry_name(Some("shop"), base).unwrap(), "shop");
        assert_eq!(dev_entry_name(None, base).unwrap(), "shop-dev");
        assert_eq!(dev_entry_name(Some("  shop  "), base).unwrap(), "shop");
        assert!(dev_entry_name(Some("all"), base).is_err());
        assert!(dev_entry_name(Some("bad name"), base).is_err());
    }

    /// The in-memory render absolutizes work_dir and the command, applies
    /// `-e` substitution and writes nothing.
    #[test]
    fn resolve_declaration_for_run_renders_in_memory() {
        let dir = fg_temp("render");
        let base = std::fs::canonicalize(&dir).unwrap();
        std::fs::create_dir(base.join("sub")).unwrap();
        let text = format!(
            "[program.api]\ncommand = \"{}\"\nargs = [\"-c\", \"echo ${{PORT}} ${{MODE:-dev}} ${{HOME}}\"]\n\
             work_dir = \"sub\"\nstartsecs = 0.0\nrestart = \"no\"\n",
            shell_command()
        );
        let mut vars = BTreeMap::new();
        vars.insert("PORT".to_string(), "8080".to_string());
        let run = resolve_declaration_for_run(&text, &base, "shop", None, &vars, None).unwrap();
        let p = &run.app.programs[0];
        assert!(Path::new(&p.command).is_absolute(), "{}", p.command);
        assert_eq!(p.work_dir, base.join("sub"));
        let joined = p.args.join(" ");
        assert!(joined.contains("8080"), "{joined}");
        assert!(joined.contains("dev"), "{joined}");
        assert!(
            joined.contains("${HOME}"),
            "unknown vars stay verbatim: {joined}"
        );
        assert!(!run.ignores_actions);
        // The render is purely in memory: no snapshot or record was written.
        let entries = std::fs::read_dir(&base).unwrap().count();
        assert_eq!(entries, 1, "only the `sub` directory exists");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `name = "shop"` in a directory called `shop-dev` renders normally: the
    /// declared identity is what matters, not the directory name.
    #[test]
    fn resolve_declaration_for_run_accepts_declared_name_mismatching_dir() {
        let dir = fg_temp("name");
        let base = std::fs::canonicalize(&dir).unwrap();
        let text = format!(
            "[app]\nname = \"shop\"\n\n[program.api]\ncommand = \"{}\"\n",
            shell_command()
        );
        let name = dev_entry_name(Some("shop"), &base).unwrap();
        let run = resolve_declaration_for_run(&text, &base, &name, None, &BTreeMap::new(), None)
            .expect("declared name must not be compared with the directory name");
        assert_eq!(run.app.name, "shop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A dependency on a program that is not in this declaration is a
    /// validation error naming the unknown dependency.
    #[test]
    fn resolve_declaration_for_run_rejects_unknown_dependency() {
        let dir = fg_temp("deps");
        let base = std::fs::canonicalize(&dir).unwrap();
        let text = format!(
            "[program.hook]\ncommand = \"{}\"\ndepends_on = [\"other\"]\n",
            shell_command()
        );
        let err = resolve_declaration_for_run(&text, &base, "shop", None, &BTreeMap::new(), None)
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("unknown program") && msg.contains("other"),
            "{msg}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The render reports the declarative features the foreground mode
    /// ignores (custom actions); the `log` table is no longer ignored.
    #[test]
    fn resolve_declaration_for_run_flags_ignored_features() {
        let dir = fg_temp("ignored");
        let base = std::fs::canonicalize(&dir).unwrap();
        let text = format!(
            "[program.api]\ncommand = \"{}\"\nlog = {{ max_size = \"1MB\" }}\n\
             [program.api.action.rebuild]\ncommand = \"echo hi\"\n",
            shell_command()
        );
        let run = resolve_declaration_for_run(&text, &base, "shop", None, &BTreeMap::new(), None)
            .unwrap();
        assert!(run.ignores_actions);
        assert_eq!(run.app.programs[0].log_file, None, "host default applies");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// configuration: a `-c` `[app-default]` log table supplies the default
    /// budget; rotation and `file` fields merge field-wise for the run.
    #[test]
    fn dev_declaration_buffer_size_and_log_table_layers() {
        let dir = fg_temp("buffer");
        let base = std::fs::canonicalize(&dir).unwrap();
        let only_buffer = format!(
            "[program.web]\ncommand = \"{}\"\nlog = {{ buffer_size = \"1MB\" }}\n",
            shell_command()
        );
        let run =
            resolve_declaration_for_run(&only_buffer, &base, "shop", None, &BTreeMap::new(), None)
                .unwrap();
        let web = run.app.programs.iter().find(|p| p.name == "web").unwrap();
        assert_eq!(web.log_buffer_bytes, Some(1024 * 1024));

        let with_rotation = format!(
            "[program.web]\ncommand = \"{}\"\n\
             log = {{ max_size = \"10MB\", buffer_size = \"1MB\" }}\n",
            shell_command()
        );
        let run = resolve_declaration_for_run(
            &with_rotation,
            &base,
            "shop",
            None,
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            run.app.programs[0].log_buffer_bytes,
            Some(1024 * 1024),
            "the budget merges field-wise with the rotation fields"
        );
        assert_eq!(run.app.programs[0].log_max_size, Some(10 * 1024 * 1024));
        assert_eq!(run.app.programs[0].log_file, None);

        // `-c` [app-default] log.buffer_size is a default the declaration can
        // override; a declaration without it inherits the default.
        let no_log = format!("[program.web]\ncommand = \"{}\"\n", shell_command());
        let defaults = AppDefaults {
            log: Some(LogOptions {
                buffer_size: Some("2MB".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let run = resolve_declaration_for_run(
            &no_log,
            &base,
            "shop",
            None,
            &BTreeMap::new(),
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(run.app.programs[0].log_buffer_bytes, Some(2 * 1024 * 1024));
        let run = resolve_declaration_for_run(
            &only_buffer,
            &base,
            "shop",
            None,
            &BTreeMap::new(),
            Some(&defaults),
        )
        .unwrap();
        assert_eq!(
            run.app.programs[0].log_buffer_bytes,
            Some(1024 * 1024),
            "the declaration still wins over the -c default"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// configuration: the removed `log_buffer_lines` key is rejected by every
    /// config action (set/get/delete and writes over an old file), naming the
    /// replacement `log_buffer_size` and never silently interpreted as lines.
    #[test]
    fn removed_log_buffer_lines_key_is_rejected_by_config_actions() {
        for pair in ["log_buffer_lines=2000", "daemon.log_buffer_lines=2000"] {
            let msg = parse_sets(&[pair.to_string()]).unwrap_err().to_string();
            assert!(
                msg.contains("removed") && msg.contains("log_buffer_size"),
                "{pair}: {msg}"
            );
        }
        let msg = config_effective_value(None, "log_buffer_lines")
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("removed") && msg.contains("log_buffer_size"),
            "{msg}"
        );
        let msg = format!(
            "{:#}",
            config_apply_deletes(
                "[daemon]\nlog_buffer_lines = 1000\n",
                &["log_buffer_lines".to_string()],
            )
            .unwrap_err()
        );
        assert!(
            msg.contains("removed") && msg.contains("log_buffer_size"),
            "{msg}"
        );
        // A file still carrying the old key cannot be modified silently.
        let msg = format!(
            "{:#}",
            config_apply_sets(
                "[daemon]\nlog_buffer_lines = 1000\n",
                &[("log_level".to_string(), KeyValue::Str("debug".into()))],
            )
            .unwrap_err()
        );
        assert!(
            msg.contains("log_buffer_lines") && msg.contains("log_buffer_size"),
            "{msg}"
        );
    }

    /// configuration: `config --set log_buffer_size=4MB` stores and displays
    /// the size string verbatim; `--delete` falls back to the 2MB default.
    #[test]
    fn config_set_get_delete_roundtrips_log_buffer_size_string() {
        let base = "[daemon]\nsocket = \"/tmp/ak.sock\"\n";
        let sets = parse_sets(&["log_buffer_size=4MB".to_string()]).unwrap();
        let rendered = config_apply_sets(base, &sets).unwrap();
        assert!(rendered.contains("log_buffer_size = \"4MB\""), "{rendered}");
        assert_eq!(
            config_effective_value(Some(&rendered), "log_buffer_size").unwrap(),
            "4MB"
        );
        let deleted =
            match config_apply_deletes(&rendered, &["log_buffer_size".to_string()]).unwrap() {
                DeleteOutcome::Changed(t) => t,
                other => panic!("expected Changed, got {other:?}"),
            };
        assert_eq!(
            config_effective_value(Some(&deleted), "log_buffer_size").unwrap(),
            "2MB"
        );
        // Default from a missing file is the same 2MB string.
        assert_eq!(
            config_effective_value(None, "log_buffer_size").unwrap(),
            "2MB"
        );
    }
}
