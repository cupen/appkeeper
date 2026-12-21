//! Acceptance e2e for the apply-workflow + app-registry + actions changes
//! (`cargo run -p xtask -- e2e`).
//!
//! Drives the REAL daemon binary end-to-end, in two passes:
//!
//! - CLI pass — the acceptance checklist as executable scenarios (spec:
//!   apply-workflow, configuration, control-plane, shell-client,
//!   app-registry, actions, glossary):
//!   A. detect does not touch processes (periodic + reload preview),
//!   B. scoped apply leaves other apps untouched,
//!   C. --restart restarts unchanged programs but never a user-stopped one,
//!   D. online `compose` enters pending and starts on apply,
//!   E. no-change apply is idempotent,
//!   G. compose-process scaffold: offline `--apply` pulls the daemon up and
//!      `--env` parse errors exit 2 (G0, daemon not yet running) → generate →
//!      apply → no-change re-add → changed re-add + `apply all` → `--apply`
//!      one-step (app-scoped) → reserved `all` rejected → remove refuses a
//!      live app, and stop-then-remove deletes the generated file in one step.
//!   RG. remove guard: live app 409, stop-then-remove one step, apply batch
//!   refusal (`remove_guard_pass`).
//!   H. actions (actions/glossary change): offline declaration + rejection
//!      cases (charset / unknown variable / reserved word / timeout range),
//!      then online: `--app` fan-out order + user_stopped coverage, custom
//!      action success with variable substitution, work_dir resolution,
//!      timeout tree kill, same-action mutual exclusion, chained
//!      `ak restart` inside an action, stopped-program pid→empty,
//!      signal whitelist in/out + not-running (unix).
//!   K. config subcommand (add-config-subcommand): init (defaults + comments
//!      + app dir + example.toml.sample), get (defaults / file values /
//!      multi-key), strong-typed set (comments and key order preserved),
//!      rejection paths (unknown key, type violation, missing file, init
//!      overwrite), delete (default fallback, idempotent, unknown table),
//!      and `--edit` through a fake $EDITOR (valid + invalid). The webui
//!      keys ride the same engine (K16: set/get/delete on webui.listen and
//!      the whole [webui] table).
//!   RDF. run-daemon-first (run-daemon-first change): its own workspace with
//!        an EMPTY app_dir. Offline every `start` form and ad-hoc `run` form
//!        exits 3 without deriving a daemon (RDF0). Online: ad-hoc `run --`
//!        and `start <app> [<program>]` return `{program, config_path, pid}`
//!        and `--json` is machine-readable (RDF1-5); a single-program `start`
//!        blocks for `startsecs` (RDF6); failure paths (unresolvable command,
//!        early exit, name collision, reserved `all`) leave no
//!        `.toml`/`.toml.pending` residue (RDF7-10); a mid-flight reload sees
//!        only the non-`.toml` placeholder (RDF11); health-probed runs stream
//!        progress and either return a pid or fail with no residue (RDF12-13);
//!        a failed rename keeps the process and prints the full config, and a
//!        re-run detects the residual, refuses non-interactively, then
//!        re-lands on confirm without restarting (RDF14-16); the built-in
//!        `app_dir` default is `app.d` (RDF17).
//!   SA. standalone programs (add-standalone-programs): `run` registration
//!       and `<stem>`/`<stem>-1` auto-naming, explicit duplicate 409s with
//!       zero side effects, the removed `--app` flag (exit 2), `--force`
//!       overwrite and byte-identical no-op, an old-format `adhoc/` record
//!       (with `[app]`) loading and starting, the unified target grammar
//!       (`<program>`, `<app>/<program>`, `<app>/all`, bare app-name hint,
//!       reserved `all`), and the standalone exclusion from `/v1/apps`
//!       fan-out.
//! - foreground run pass (add-foreground-run): `ak dev` with the daemon
//!   offline — elevation is refused with exit 2 before the declaration is
//!   read, a declaration without `restart` still starts (with `depends_on`
//!   gating the dependent), SIGTERM shuts down with exit 130, a single
//!   program's exit code is passed through with unprefixed stdout, and the
//!   project gains no artifacts.
//! - webui lifecycle pass (config-driven-webui): the daemon boots with
//!   `ak daemon start` and a `[webui]` section in daemon.toml; W1 deletes the
//!   section + `ak config --reload` → connection refused, W2 sets a new listen
//!   + reload → serving on the new address, W3 restores the listen + reload →
//!   rebind, W4/W5 occupy then free the listen → reload degrades with a note
//!   and recovers, W7 boots a second daemon with a bare `[webui]` → serves the
//!   built-in default 127.0.0.1:9877 and the console exits with the daemon.
//!   W1b/W6b cover `ak webui`: a disabled console exits 1 with the enable
//!   command, and `--print-url`/`--json` expose the auto bootstrap URL whose
//!   token survives a reload.
//!   Offline: G0c2 pins `ak webui` as a real daemon-first command (exit 3 when
//!   the daemon is down) while `system webui` stays removed, G0c3 covers the
//!   shell exit-3 contract, G0d2 rejects an unknown `[webui]` key through
//!   `validate`.
//! - webui pass — a real browser (playwright, chromium) against the embedded
//!   console: the pending badge appears after a disk edit, "Apply 此应用"
//!   (app-scope) confirms and applies, the result text renders, and a second
//!   app's pending is untouched by the scoped apply.
//! - byte-budget pass (byte-budget-log-buffer): an isolated daemon proves the
//!   shared out+err byte budget end to end — daemon/program
//!   `log_buffer_bytes` projections, cross-stream oldest-first eviction,
//!   overlong-line UTF-8 truncation in tail/follow while the disk files keep
//!   the full original lines.
//! - windows service pass (Windows + admin only, add-windows-service-registration):
//!   `daemon install --name ak-xtask-e2e-<pid> --desc e2e --now` against a throwaway
//!   config, read the registration back through the windows-service crate
//!   (binpath/`daemon start --service`/AutoStart/failure actions/description),
//!   watch the service reach RUNNING and supervise the test app via the control
//!   plane, then `daemon uninstall` and confirm an idempotent second uninstall.
//!   A non-admin shell warns and skips; an sc.exe stop+delete scrub guard
//!   guarantees no `ak-xtask-e2e-*` service is left behind on failure.
//! - harden-daemon-autostart pass: BS (boot simulation — the same config runs
//!   `daemon start --foreground` rounds; pull-up per restart policy, the
//!   unless-stopped user-stop record persists in the explicit state_dir,
//!   managed_by stays null and `daemon shutdown` exits 0), SD (state_dir
//!   isolation — a log_dir change cannot lose the record, the legacy
//!   `<log_dir>/state.json` is migrated once and never overwrites an existing
//!   target), SM (AK_E2E_SYSTEMD=1 + root gated real-systemd smoke: the
//!   hardened unit's keys and section placement, managed_by=systemd under the
//!   unit, shutdown 409 naming `systemctl stop <unit>`, graceful stop with no
//!   leftover children, uninstall keeps the StateDirectory).
//!
//! Fast correctness tests stay in `cargo test` + `pnpm test`; this harness
//! exists because these paths span process boundaries (child processes, HTTP,
//! WS, a browser) and take ~20-40s.

use appkeeper::DECLARATION_FILE;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use anyhow::anyhow;
use anyhow::{Context, Result, bail};

pub(crate) struct Args {
    pub keep: bool,
    /// Skip the browser pass (no node/playwright on the machine).
    pub no_browser: bool,
}

// -- workspace -------------------------------------------------------------

struct Workspace {
    root: PathBuf,
    /// The control endpoint the daemon config pins: a filesystem path on unix,
    /// a pipe name on Windows (unix-socket-control-plane: the control plane
    /// serves a local IPC endpoint, not a TCP port).
    control_socket: PathBuf,
    webui_port: u16,
}

impl Workspace {
    fn config_arg(&self) -> String {
        format!("{}", self.root.join("daemon.toml").display())
    }
}

fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

/// alpha: web + worker. beta: job. Both restart = "always".
fn setup_workspace(tag: &str) -> Result<Workspace> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs", "app-alpha", "app-beta"] {
        std::fs::create_dir_all(root.join(d)).context("create workspace dirs")?;
    }
    let webui_port = free_port()?;
    // Forward slashes in the TOML basic string: a raw Windows path would
    // put invalid `\U`-style escapes into the config.
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    // The persistent state rides an EXPLICIT state_dir inside the workspace
    // (harden-daemon-autostart): the derived default (~/.local/state/appkeeper
    // for a non-root run) would couple every scenario to one shared record
    // file and leak user-stop state across workspaces.
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    // The web console is config-driven: the `[webui]` section enables it and
    // pins its port for the browser pass. `[app-default] restart = "always"`
    // mirrors what `config --init` renders, so the scaffolded apps in this
    // workspace get the supervised experience (the built-in cascade default is
    // `no`). `app_dir = "apps"` keeps this workspace on the explicit name the
    // scenarios below use (run-daemon-first changed the built-in default).
    // The control plane rides a local IPC endpoint inside the workspace
    // (unix-socket-control-plane): a socket path on unix, a pipe name on
    // Windows. The temp-dir prefix is short so `sun_path` (~107 bytes) is
    // never an issue.
    let control_socket = control_socket_in(&root);
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.5\napp_dir = \"apps\"\n\n[app-default]\nrestart = \"always\"\n\n[webui]\nlisten = \"127.0.0.1:{webui_port}\"\n",
            socket = socket_toml_value(&control_socket),
        ),
    )?;
    std::fs::write(
        root.join("app-alpha").join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n\n[program.worker]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    std::fs::write(
        root.join("app-beta").join(DECLARATION_FILE),
        "[app]\ndesc = \"beta app\"\nrestart = \"always\"\n\n[program.job]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    link_registration(
        &root.join("app-alpha").join(DECLARATION_FILE),
        &root.join("apps/alpha.toml"),
    )?;
    link_registration(
        &root.join("app-beta").join(DECLARATION_FILE),
        &root.join("apps/beta.toml"),
    )?;
    Ok(Workspace {
        root,
        control_socket,
        webui_port,
    })
}

/// The control endpoint for a workspace: `<root>/ak.sock` on unix (a short
/// temp-dir prefix keeps it inside the ~107-byte `sun_path` budget),
/// `\\.\pipe\ak-e2e-<name>.sock` on Windows.
fn control_socket_in(root: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        let _ = root; // used above
        root.join("ak.sock")
    }
    #[cfg(windows)]
    {
        let name = format!(
            r"\\.\pipe\ak-e2e-{}-{}.sock",
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "ws".into()),
            std::process::id()
        );
        PathBuf::from(name)
    }
}

/// The TOML value for a `[daemon] socket` entry: a basic string on unix, a
/// literal string on Windows (backslashes must survive unescaped).
fn socket_toml_value(ep: &Path) -> String {
    #[cfg(unix)]
    {
        format!("{:?}", ep.to_string_lossy())
    }
    #[cfg(windows)]
    {
        format!("'{}'", ep.to_string_lossy())
    }
}

/// The current uid (via `id -u`), for asserting the uid-layered default
/// endpoint in the config scenarios. Windows has none (the pipe name carries
/// the user instead), where this returns 0 and the uid assertions are skipped.
fn current_uid_e2e() -> u32 {
    #[cfg(unix)]
    {
        std::process::Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
            .unwrap_or(0)
    }
    #[cfg(windows)]
    {
        0
    }
}

/// Whether passwordless `sudo` is usable: the handoff e2e needs euid 0 from a
/// non-root caller, and a prompt would hang the non-interactive harness.
fn sudo_available() -> bool {
    Command::new("sudo")
        .args(["-n", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Does the printed value match the platform's built-in default control
/// endpoint? Unix: the uid-layered socket path; Windows: the per-user named
/// pipe (its exact name carries the account, asserted by unit tests).
fn default_socket_matches(out: &str) -> bool {
    let value = out.trim();
    if cfg!(unix) {
        value == format!("/run/appkeeper/{}/ak.sock", current_uid_e2e())
    } else {
        value.starts_with(r"\\.\pipe\ak-") && value.ends_with(".sock")
    }
}

/// The `apps/adhoc/web.toml` fragment as the CLI prints it (run products land
/// in the `adhoc/` area, add-compose-up D1): path separators differ per
/// platform.
fn apps_web_seg() -> String {
    if cfg!(windows) {
        r"apps\adhoc\web.toml".to_string()
    } else {
        "apps/adhoc/web.toml".to_string()
    }
}

/// Register a config as `app_dir/<name>.toml` — symlink where available,
/// hard-link fallback (unprivileged Windows), mirroring registry::make_link.
fn link_registration(target: &Path, link: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)?;
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(target, link).is_err() {
            std::fs::hard_link(target, link)?;
        }
    }
    Ok(())
}

// -- daemon lifecycle --------------------------------------------------------

struct Daemon {
    child: Child,
}

/// `curl --unix-socket <ep> http://localhost<path>`: the control plane speaks
/// HTTP/1.1 over the local IPC endpoint, so plain curl is the harness client
/// (and doubles as the operator troubleshooting contract, spec 8.4).
fn curl_socket(endpoint: &Path, args: &[&str], path: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.arg("-s");
    // Separate value: `--unix-socket=<path>` is only accepted by curl 8.15+,
    // while Debian bookworm ships 7.88.
    cmd.arg("--unix-socket").arg(endpoint);
    cmd.args(args);
    cmd.arg(format!("http://localhost{path}"));
    cmd
}

/// GET a control-plane path over the socket; returns (status, body).
fn socket_get(endpoint: &Path, path: &str) -> Result<(u16, String)> {
    control_http(endpoint, "GET", path, None)
}

/// Is the daemon healthy on this control endpoint?
fn socket_health_ok(endpoint: &Path) -> bool {
    matches!(socket_get(endpoint, "/v1/health"), Ok((c, _)) if c == 200)
}

/// One raw HTTP exchange with the control endpoint; returns (status, body).
///
/// Unix shells out to `curl --unix-socket`. Windows cannot: curl's AF_UNIX
/// never reaches a Win32 named pipe (unix-socket-control-plane), so it speaks
/// HTTP/1.1 through PowerShell's NamedPipeClientStream — request headers end
/// with `Connection: close` and the body is read to EOF, matching the
/// control plane's own framing.
fn control_http(
    endpoint: &Path,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String)> {
    if cfg!(unix) {
        let mut args: Vec<&str> = vec!["-o", "-", "-w", "\n%{http_code}", "-X", method];
        if let Some(b) = body {
            args.extend(["-d", b]);
        }
        let out = curl_socket(endpoint, &args, path)
            .output()
            .context("curl the control socket")?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let (resp, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
        return Ok((code.trim().parse().unwrap_or(0), resp.to_string()));
    }
    let pipe_name = endpoint
        .to_string_lossy()
        .strip_prefix(r"\\.\pipe\")
        .context("control endpoint is not a Win32 named pipe")?
        .to_string();
    // Parameters ride environment variables: no quoting/escaping of the
    // endpoint name or JSON body survives into the PowerShell source.
    let script = r#"
$p = New-Object System.IO.Pipes.NamedPipeClientStream('.', $env:AK_PIPE, [System.IO.Pipes.PipeDirection]::InOut)
$p.Connect(5000)
$sw = New-Object System.IO.StreamWriter($p)
$sw.NewLine = "`r`n"
$sw.WriteLine(($env:AK_METHOD + ' ' + $env:AK_PATH + ' HTTP/1.1'))
$sw.WriteLine('Host: localhost')
$sw.WriteLine('Connection: close')
$len = 0
if ($env:AK_BODY) { $len = [System.Text.Encoding]::UTF8.GetByteCount($env:AK_BODY) }
$sw.WriteLine(('Content-Length: ' + $len))
$sw.WriteLine('')
if ($env:AK_BODY) { $sw.Write($env:AK_BODY) }
$sw.Flush()
$ms = New-Object System.IO.MemoryStream
$p.CopyTo($ms)
$sw.Dispose(); $p.Dispose()
$bytes = $ms.ToArray()
$sep = -1
for ($i = 0; $i -lt $bytes.Length - 3; $i++) {
  if ($bytes[$i] -eq 13 -and $bytes[$i+1] -eq 10 -and $bytes[$i+2] -eq 13 -and $bytes[$i+3] -eq 10) { $sep = $i; break }
}
if ($sep -lt 0) { [Console]::Out.Write("`n0"); exit }
$head = [System.Text.Encoding]::ASCII.GetString($bytes, 0, $sep)
$first = ($head -split "`r`n")[0]
$code = '0'
if ($first -match 'HTTP/\S+ (\d{3})') { $code = $Matches[1] }
# The run endpoint streams NDJSON as chunked transfer encoding; de-chunk at
# the byte level (curl does this for the unix path).
$out = New-Object System.IO.MemoryStream
if ($head -match '(?i)Transfer-Encoding:\s*chunked') {
  $pos = $sep + 4
  while ($pos -lt $bytes.Length) {
    $le = $pos
    while ($le -lt $bytes.Length - 1 -and !($bytes[$le] -eq 13 -and $bytes[$le+1] -eq 10)) { $le++ }
    $hex = [System.Text.Encoding]::ASCII.GetString($bytes, $pos, $le - $pos).Split(';')[0].Trim()
    $size = [Convert]::ToInt32($hex, 16)
    if ($size -eq 0) { break }
    $out.Write($bytes, $le + 2, $size)
    $pos = $le + 2 + $size + 2
  }
} else {
  $out.Write($bytes, $sep + 4, $bytes.Length - $sep - 4)
}
$text = [System.Text.Encoding]::UTF8.GetString($out.ToArray())
[Console]::Out.Write($text + "`n" + $code)
"#;
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .env("AK_PIPE", &pipe_name)
        .env("AK_METHOD", method)
        .env("AK_PATH", path)
        .env("AK_BODY", body.unwrap_or(""))
        .output()
        .context("powershell pipe client")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (resp, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    Ok((code.trim().parse().unwrap_or(0), resp.to_string()))
}

fn spawn_daemon(bin: &Path, ws: &Workspace) -> Result<Daemon> {
    // The daemon must not inherit our stdio (see stress.rs for the reasons),
    // but its output lands in workspace files so a crash leaves evidence.
    let out = std::fs::File::create(ws.root.join("daemon.out.log"))?;
    let err = out.try_clone()?;
    let mut child = Command::new(bin)
        .arg("--config")
        .arg(ws.root.join("daemon.toml"))
        .args(["daemon", "start", "--foreground"])
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .context("spawn daemon")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if Instant::now() > deadline {
            let _ = child.kill();
            bail!("daemon did not become healthy in 20s");
        }
        if let Ok(Some(_)) = child.try_wait() {
            let log = std::fs::read_to_string(ws.root.join("daemon.out.log")).unwrap_or_default();
            bail!("daemon exited during startup: {}", log.trim());
        }
        // Readiness rides the control socket — there is no control port to
        // poll (and the console may not even be enabled in a given workspace).
        if socket_health_ok(&ws.control_socket) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(Daemon { child })
}

fn shutdown_daemon(ws: &Workspace, daemon: &mut Daemon) {
    let _ = control_http(&ws.control_socket, "POST", "/v1/shutdown", None);
    for _ in 0..60 {
        if matches!(daemon.child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = daemon.child.kill();
    let _ = daemon.child.wait();
}

// -- helpers -------------------------------------------------------------------

fn cli(bin: &Path, ws: &Workspace, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?}", args))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        bail!(
            "appkeeper {:?} failed ({}): {}{}",
            args,
            out.status,
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(stdout)
}

/// Run the CLI expecting FAILURE; returns (success, exit code, stdout+stderr).
fn cli_try(bin: &Path, ws: &Workspace, args: &[&str]) -> Result<(bool, i32, String)> {
    let out = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?}", args))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let code = out.status.code().unwrap_or(-1);
    Ok((out.status.success(), code, combined))
}

/// Run the CLI with extra environment overrides and keep the two output
/// streams separate: `None` removes a variable, `Some(v)` sets it. Needed by
/// the `ak webui` degradation steps, which must observe stdout and stderr
/// independently (URL vs `ak: warning:` line) while forcing the session
/// (DISPLAY/WAYLAND_DISPLAY) and the launcher lookup (PATH). The CLI is
/// invoked by absolute path, so overriding PATH only affects its children.
fn cli_try_env(
    bin: &Path,
    ws: &Workspace,
    args: &[&str],
    envs: &[(&str, Option<&str>)],
) -> Result<(bool, i32, String, String)> {
    let mut cmd = Command::new(bin);
    cmd.arg("--config").arg(ws.config_arg()).args(args);
    for (key, value) in envs {
        match value {
            Some(value) => {
                cmd.env(key, value);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
    let out = cmd
        .output()
        .with_context(|| format!("run appkeeper {:?} (env {envs:?})", args))?;
    Ok((
        out.status.success(),
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

/// The single line a stream carries, or `None` when it is empty or has more
/// than one line (a trailing newline is allowed). Used to pin the `ak webui`
/// contract: exactly one URL on stdout and exactly one warning on stderr.
fn single_line(stream: &str) -> Option<&str> {
    let body = stream.strip_suffix('\n').unwrap_or(stream);
    let body = body.strip_suffix('\r').unwrap_or(body);
    if body.is_empty() || body.contains('\n') || body.contains('\r') {
        None
    } else {
        Some(body)
    }
}

/// Run the CLI against an explicit daemon config (for bad-config scenarios
/// where the workspace's own daemon.toml must stay valid), expecting FAILURE.
fn cli_try_cfg(bin: &Path, cfg: &Path, args: &[&str]) -> Result<(bool, i32, String)> {
    let out = Command::new(bin)
        .arg("--config")
        .arg(cfg)
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?} (cfg {})", args, cfg.display()))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let code = out.status.code().unwrap_or(-1);
    Ok((out.status.success(), code, combined))
}

/// Run the CLI with the exact argv given (no `--config` prefix). The removed
/// daemon-form interception happens before clap, so those scenarios exercise
/// the real command line from the spec instead of the helper's global flag.
fn cli_try_raw(bin: &Path, args: &[&str]) -> Result<(bool, i32, String)> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?}", args))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let code = out.status.code().unwrap_or(-1);
    Ok((out.status.success(), code, combined))
}

/// Run the CLI against an explicit daemon config, expecting SUCCESS.
fn cli_cfg(bin: &Path, cfg: &Path, args: &[&str]) -> Result<String> {
    let (ok, _code, combined) = cli_try_cfg(bin, cfg, args)?;
    if !ok {
        bail!(
            "appkeeper {:?} (cfg {}) failed: {combined}",
            args,
            cfg.display()
        );
    }
    Ok(combined)
}

/// HTTP status code + body of a control-plane request (like `api`, but the
/// status code is kept so error mappings can be asserted).
fn api_checked(ws: &Workspace, method: &str, path: &str, body: &str) -> Result<(u16, String)> {
    control_http(
        &ws.control_socket,
        method,
        path,
        if body.is_empty() { None } else { Some(body) },
    )
}

/// A `sleep` executable for the scaffold scenarios: standard locations on
/// unix, PATH search elsewhere (Git for Windows ships one).
fn find_sleep() -> Result<PathBuf> {
    if cfg!(unix) {
        for p in ["/usr/bin/sleep", "/bin/sleep"] {
            if Path::new(p).is_file() {
                return Ok(PathBuf::from(p));
            }
        }
    }
    let exe = if cfg!(windows) { "sleep.exe" } else { "sleep" };
    let mut found = None;
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join(exe);
            if cand.is_file() {
                found = Some(cand);
                break;
            }
        }
    }
    let src = found.context("no `sleep` executable found — needed by the scaffold e2e scenario")?;
    // A space-bearing path ("C:\Program Files\Git\...") makes the scaffold
    // render one quoted command line and drop the `args` key; copy it (plus
    // its MSYS runtime) to a space-free path so both keys stay in play.
    if !src.display().to_string().chars().any(char::is_whitespace) {
        return Ok(src);
    }
    let dst_dir = std::env::temp_dir().join("ak-xtask-e2e-bin");
    std::fs::create_dir_all(&dst_dir)?;
    let dst = dst_dir.join(exe);
    if !dst.is_file() {
        std::fs::copy(&src, &dst)
            .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
        if let Some(dll) = src.parent().map(|d| d.join("msys-2.0.dll"))
            && dll.is_file()
        {
            let _ = std::fs::copy(&dll, dst_dir.join("msys-2.0.dll"));
        }
    }
    Ok(dst)
}

fn api(ws: &Workspace, path: &str) -> Result<String> {
    let (code, body) = control_http(&ws.control_socket, "GET", path, None)?;
    if !(200..300).contains(&code) {
        bail!("GET {path} -> {code}");
    }
    Ok(body)
}

/// pid of a program via the control plane (None = not running or unknown).
fn pid_of(ws: &Workspace, program: &str) -> Result<Option<u32>> {
    let (code, body) = socket_get(&ws.control_socket, &format!("/v1/programs/{program}"))?;
    if code == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&code) {
        bail!("GET {program} -> {code}: {body}");
    }
    let v: serde_json::Value = serde_json::from_str(&body)?;
    Ok(v.get("pid").and_then(|p| p.as_u64()).map(|p| p as u32))
}

fn wait_running(ws: &Workspace, program: &str) -> Result<u32> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(pid) = pid_of(ws, program)? {
            return Ok(pid);
        }
        if Instant::now() > deadline {
            bail!("{program} never reached running");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn wait_pending_empty(ws: &Workspace) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v = api(ws, "/v1/pending")?;
        let v: serde_json::Value = serde_json::from_str(&v)?;
        if v.get("programs")
            .and_then(|p| p.as_array())
            .map(|a| a.is_empty())
            .unwrap_or(true)
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("pending never cleared: {v}");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn step(name: &str) {
    println!("\n==> {name}");
}

fn expect(cond: bool, what: &str) -> Result<()> {
    if !cond {
        bail!("assertion failed: {what}");
    }
    println!("    ok: {what}");
    Ok(())
}

/// Blank the fields that legitimately differ between two successive status
/// reads (uptime advances, and the host metrics sampler may tick) so the
/// `ps --out json` / `GET /v1/status` parity check compares the contract.
fn normalize_volatile(v: &mut serde_json::Value) {
    if let Some(d) = v.get_mut("daemon") {
        d["uptime_secs"] = serde_json::json!(0);
        d["system"] = serde_json::Value::Null;
    }
    if let Some(programs) = v.get_mut("programs").and_then(|p| p.as_array_mut()) {
        for p in programs {
            p["uptime_secs"] = serde_json::json!(0);
            p["cpu_percent"] = serde_json::Value::Null;
            p["mem_bytes"] = serde_json::Value::Null;
            p["log_rate"] = serde_json::Value::Null;
        }
    }
}

// -- offline pass ----------------------------------------------------------------

/// Runs BEFORE the daemon exists. The "take effect now" entries (`compose --apply`
/// and the run ad-hoc form) auto-pull the daemon up in the background instead
/// of failing (background-daemon spec); the pulled-up daemon is shut down
/// again so the later offline scenarios still see a dead control plane.
/// `--env` parse errors exit with the config code before anything is registered.
fn offline_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    let sleep = find_sleep()?;

    step("G0. offline `compose --apply` auto-pulls the daemon up (background-daemon)");
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "offline-demo",
            "--apply",
        ],
    )?;
    expect(
        ok,
        &format!(
            "offline compose --apply now succeeds by pulling the daemon up, got code {code}: {combined}"
        ),
    )?;
    expect(
        ws.root.join("apps/offline-demo.toml").is_file(),
        "the generated config is on disk",
    )?;
    expect(
        !combined.contains("daemon is offline") && !combined.contains("daemon unreachable"),
        "no more 'daemon offline' error: {combined}",
    )?;
    expect(
        combined.contains("offline-demo"),
        "the report names the new app",
    )?;
    // The pulled-up daemon is serving and knows the new app (its scaffolded
    // `sleep` with no args exits immediately, so only presence is asserted).
    expect(
        api(ws, "/v1/status")?.contains("offline-demo"),
        "the auto-pulled daemon loaded the new app",
    )?;
    // The daemon is now serving; shut it down so the offline scenarios below
    // (and the explicit daemon spawn) see a clean, offline control plane.
    cli(bin, ws, &["daemon", "shutdown"])?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let up = socket_health_ok(&ws.control_socket);
        if !up {
            break;
        }
        if Instant::now() > deadline {
            bail!("the auto-pulled-up daemon did not shut down");
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    step("G0b. `--env` without '=' / with an empty key exits 2 (config error)");
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "env-bad",
            "--env",
            "NOEQUALS",
        ],
    )?;
    expect(
        !ok && code == 2,
        &format!("--env missing '=' exits 2, got {code}"),
    )?;
    expect(combined.contains("--env"), "error names the offending flag")?;
    expect(
        !ws.root.join("apps/env-bad.toml").exists(),
        "bad --env registers nothing",
    )?;
    let (ok, code, _) = cli_try(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "env-bad",
            "--env",
            "NOEQUALS",
        ],
    )?;
    expect(
        !ok && code == 2,
        &format!("--env missing '=' exits 2, got {code}"),
    )?;
    expect(combined.contains("--env"), "error names the offending flag")?;
    expect(
        !ws.root.join("apps/env-bad.toml").exists(),
        "bad --env registers nothing",
    )?;
    let (ok, code, _) = cli_try(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "env-bad",
            "--env",
            "=v",
        ],
    )?;
    expect(
        !ok && code == 2,
        &format!("empty --env key exits 2, got {code}"),
    )?;
    expect(
        !ws.root.join("apps/env-bad.toml").exists(),
        "empty --env key registers nothing",
    )?;

    step("G0c. `ak ps` with no daemon is unreachable (exit 3)");
    let (ok, code, combined) = cli_try(bin, ws, &["ps"])?;
    expect(
        !ok && code == 3,
        &format!("ps without a daemon exits 3, got {code}"),
    )?;
    expect(
        combined.contains("unreachable"),
        "the error says the daemon is unreachable",
    )?;

    step("G0c1. six removed verbs and bare `daemon` are usage errors (exit 2)");
    // control-plane spec: `ak status|list|shutdown|add|service|reload ...` report
    // an unknown subcommand — no alias, no migration hint — and bare `ak daemon`
    // reports the four-subcommand usage error.
    for bad in [
        &["status"][..],
        &["list"][..],
        &["shutdown"][..],
        &["add", "."][..],
        &["service", "install"][..],
        &["service", "uninstall"][..],
        &["reload"][..],
    ] {
        let (ok, code, combined) = cli_try(bin, ws, bad)?;
        expect(
            !ok && code == 2,
            &format!("{bad:?} is an unknown subcommand with exit 2, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("unrecognized subcommand"),
            &format!("{bad:?} reports `unrecognized subcommand`: {combined:?}"),
        )?;
    }
    // Raw argv: `cli_try` would prepend the global `--config`, which is the
    // old unit signature (`ak --config <p> daemon`) and takes the upgrade
    // branch instead of the plain bare-daemon usage error.
    let (ok, code, combined) = cli_try_raw(bin, &["daemon"])?;
    expect(
        !ok && code == 2,
        &format!("bare `ak daemon` exits 2, got {code}: {combined:?}"),
    )?;
    for sub in ["start", "install", "uninstall", "shutdown"] {
        expect(
            combined.contains(sub),
            &format!("the bare-daemon usage error lists {sub}: {combined:?}"),
        )?;
    }

    step("G0c1b. offline `ps --all` degrades to the registry listing (exit 0)");
    // control-plane spec: no `--all` stays exit 3; `--all` prints the local
    // registry with a daemon-offline note and exits 0; `--all --out json`
    // prints only the registry array.
    let (ok, code, combined) = cli_try(bin, ws, &["ps", "--all"])?;
    expect(
        ok && code == 0,
        &format!("offline `ps --all` exits 0, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("daemon offline") && combined.contains("local registry"),
        &format!("the degradation is labelled as a daemon-offline registry view: {combined:?}"),
    )?;
    // The workspace registered alpha/beta before the pass; the two offline
    // apps from G0 were removed at the end of this pass.
    for name in ["alpha", "beta"] {
        expect(
            combined.contains(name),
            &format!("the offline listing names the registered app {name}: {combined:?}"),
        )?;
    }
    let alpha_body = ws.root.join("app-alpha").join(DECLARATION_FILE);
    expect(
        combined.contains(&alpha_body.display().to_string()),
        "the listing shows each app's config-body path",
    )?;
    // The listing carries the third documented column: the description
    // (beta declares one in the workspace fixture).
    expect(
        combined.contains("beta app"),
        &format!("the listing shows each app's description: {combined:?}"),
    )?;
    // Plain `ps` (no `--all`) must NOT degrade, whatever the output format.
    let (ok, code, combined) = cli_try(bin, ws, &["ps", "--out", "json"])?;
    expect(
        !ok && code == 3,
        &format!("offline `ps --out json` stays exit 3, got {code}: {combined:?}"),
    )?;
    // stdout only: the offline note rides stderr (cli() bails on non-zero).
    let combined = cli(bin, ws, &["ps", "--all", "--out", "json"])?;
    let registry: serde_json::Value =
        serde_json::from_str(&combined).context("the offline --all JSON array parses")?;
    expect(
        registry.is_array(),
        &format!("the offline degradation prints the registry array alone: {combined:?}"),
    )?;
    let names: Vec<&str> = registry
        .as_array()
        .map(|a| a.iter().filter_map(|r| r["name"].as_str()).collect())
        .unwrap_or_default();
    expect(
        names.contains(&"alpha") && names.contains(&"beta"),
        &format!("the JSON array carries the registered apps: {names:?}"),
    )?;
    expect(
        registry
            .as_array()
            .map(|a| a.iter().all(|r| r["config_path"].is_string()))
            .unwrap_or(false),
        "each JSON entry carries its config_path",
    )?;
    expect(
        registry
            .as_array()
            .map(|a| {
                a.iter()
                    .any(|r| r["name"] == "beta" && r["description"] == "beta app")
            })
            .unwrap_or(false),
        &format!("each JSON entry carries its description: {registry:?}"),
    )?;

    step(
        "G0c2. `ak webui` is daemon-first; `system webui` stays removed (add-webui-launch-command)",
    );
    // control-plane spec (控制台打开命令): the command exists and is
    // daemon-first — offline it reports the unreachable daemon and exits 3
    // without pulling one up or attempting a browser. The retired
    // `system webui` keeps its unknown-subcommand rejection.
    for args in [&["webui"][..], &["webui", "--print-url"][..]] {
        let (ok, code, combined) = cli_try(bin, ws, args)?;
        expect(
            !ok && code == 3,
            &format!("offline {args:?} exits 3, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("unreachable"),
            &format!("offline {args:?} says the daemon is unreachable: {combined:?}"),
        )?;
    }
    let (ok, _code, combined) = cli_try(bin, ws, &["system", "webui"])?;
    expect(
        !ok && combined.contains("unrecognized subcommand"),
        &format!("`system webui` must stay an unknown subcommand: {combined:?}"),
    )?;

    step(
        "G0c2b. a missing default endpoint names another account's endpoint directory (explain-unreachable-daemon)",
    );
    // control-plane spec（连不上守护时的原因诊断）: the diagnostic reads the
    // real `/run/appkeeper` root, so exercising it needs a directory owned by
    // another account there — root only. Every other environment skips
    // explicitly; the classification itself is covered by the transport unit
    // tests.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
        use std::os::unix::net::UnixListener;

        /// What this host allows: a probe endpoint owned by another account,
        /// or the reason one cannot be built.
        enum Prepared {
            Skipped(String),
            Ready(UnixListener),
        }

        let root = Path::new("/run/appkeeper");
        // A socket-less config: the client then uses the uid-derived default
        // endpoint — the shape the diagnostic explains.
        let cfg = ws.root.join("daemon-no-socket.toml");
        std::fs::write(&cfg, "[daemon]\n")?;
        let me = std::fs::metadata(&cfg)?.uid();
        let default_endpoint = root.join(me.to_string()).join("ak.sock");
        let other: u32 = 424_242;
        let foreign_dir = root.join(other.to_string());
        let foreign_endpoint = foreign_dir.join("ak.sock");

        let prepared = if !root.is_dir() {
            Prepared::Skipped(format!("{} does not exist on this host", root.display()))
        } else if default_endpoint.exists() {
            Prepared::Skipped(format!(
                "{} already exists — a live daemon owns the default endpoint",
                default_endpoint.display()
            ))
        } else if foreign_dir.exists() {
            Prepared::Skipped(format!("{} already exists", foreign_dir.display()))
        } else if let Err(e) = std::fs::create_dir(&foreign_dir) {
            Prepared::Skipped(format!(
                "cannot create {} ({e}) — this step needs root",
                foreign_dir.display()
            ))
        } else if let Err(e) = chown(&foreign_dir, Some(other), Some(other)) {
            let _ = std::fs::remove_dir(&foreign_dir);
            Prepared::Skipped(format!(
                "cannot give {} to uid {other} ({e}) — this step needs root",
                foreign_dir.display()
            ))
        } else {
            let _ = std::fs::set_permissions(&foreign_dir, std::fs::Permissions::from_mode(0o700));
            match UnixListener::bind(&foreign_endpoint) {
                Ok(listener) => Prepared::Ready(listener),
                Err(e) => {
                    let _ = std::fs::remove_dir(&foreign_dir);
                    Prepared::Skipped(format!(
                        "cannot bind a probe endpoint at {} ({e})",
                        foreign_endpoint.display()
                    ))
                }
            }
        };

        match prepared {
            Prepared::Skipped(reason) => println!("    skip: {reason}"),
            Prepared::Ready(listener) => {
                let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["webui"])?;
                // Clean up before asserting: a failed expectation must not
                // leave a foreign directory behind under /run/appkeeper.
                let connected = {
                    listener.set_nonblocking(true).ok();
                    matches!(listener.accept(), Ok(_))
                };
                drop(listener);
                let _ = std::fs::remove_file(&foreign_endpoint);
                let _ = std::fs::remove_dir(&foreign_dir);

                expect(
                    !ok && code == 3,
                    &format!("a missing default endpoint still exits 3, got {code}: {combined:?}"),
                )?;
                expect(
                    combined.contains("other endpoints")
                        && combined.contains(&format!("uid {other}"))
                        && combined.contains(&foreign_dir.display().to_string()),
                    &format!(
                        "the error names the other account's endpoint directory: {combined:?}"
                    ),
                )?;
                expect(
                    !combined.contains("http://"),
                    &format!(
                        "no console URL is printed while the daemon is unreachable: {combined:?}"
                    ),
                )?;
                expect(
                    !default_endpoint.exists(),
                    "no daemon was pulled up: the default endpoint is still absent",
                )?;
                expect(
                    !connected,
                    "the diagnostic never connected to the other account's endpoint",
                )?;
            }
        }
    }
    #[cfg(not(unix))]
    {
        println!("    skip: non-unix — there is no uid-layered endpoint root to probe");
    }

    step("G0c3. `shell -e ps` with no daemon exits 3 (shell 纳入退出码约定)");
    let (ok, code, combined) = cli_try(bin, ws, &["shell", "-e", "ps"])?;
    expect(
        !ok && code == 3,
        &format!("shell -e ps without a daemon exits 3, got {code}"),
    )?;
    expect(
        combined.contains("unreachable"),
        "the shell reports the daemon as unreachable",
    )?;
    // The retired `status`/`st`/`reload` words are unknown commands in the
    // shell (shell-client spec); `-e` passes the parse error through as a
    // general error (exit 1) and the hint names the successor word.
    for (word, want) in [
        (&["status"][..], "ps"),
        (&["st"][..], "ps"),
        (&["reload"][..], "pending"),
    ] {
        let (ok, _code, combined) = cli_try(bin, ws, &["shell", "-e", word[0]])?;
        expect(!ok, &format!("`shell -e {}` is a usage error", word[0]))?;
        expect(
            combined.contains("unknown command") && combined.contains(want),
            &format!(
                "the retired word {} hints its successor {want}: {combined:?}",
                word[0]
            ),
        )?;
    }
    // `run` is no longer a shell word either (the start verb took over).
    let (ok, _code, combined) = cli_try(bin, ws, &["shell", "-e", "run web"])?;
    expect(!ok, "`shell -e run web` is a usage error")?;
    expect(
        combined.contains("unknown command") && combined.contains("start"),
        &format!("the retired `run` word hints `start`: {combined:?}"),
    )?;

    step("G0c4. removed daemon forms of `run` are intercepted pre-clap (daemon-subcommand)");
    // The interception reads argv before clap, so the config path is never
    // resolved — the exact spec command lines can be run against a dead daemon.
    let cfg = ws.root.join("daemon-run-form.toml"); // never read, never created
    // `run --detach` → exit 2, hint points at `ak daemon start`.
    let (ok, code, combined) = cli_try_raw(bin, &["run", "--detach"])?;
    expect(
        !ok && code == 2,
        &format!("`run --detach` is intercepted with exit 2, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("ak daemon start") && !combined.contains("--detach"),
        "the detach-form hint names `ak daemon start` and no removed flag",
    )?;
    // Config-only forms (the old systemd ExecStart signature) → exit 2 and the
    // extra unit-regeneration hint, with `--config` in either position.
    for args in [
        &["run", "--config", cfg.to_str().unwrap()][..],
        &["run", &format!("--config={}", cfg.to_str().unwrap())][..],
        &["--config", cfg.to_str().unwrap(), "run"][..],
    ] {
        let (ok, code, combined) = cli_try_raw(bin, args)?;
        expect(
            !ok && code == 2,
            &format!("{args:?} is intercepted with exit 2, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("ak daemon start --foreground")
                && combined.contains("ak daemon install --force --now"),
            &format!("{args:?} hint names the foreground form and the unit regeneration command"),
        )?;
    }
    // Bare `run` carries no daemon marker: it reaches dispatch and reports the
    // two-form usage error (design D4), not the migration interceptor.
    let (ok, code, combined) = cli_try_raw(bin, &["run"])?;
    expect(
        !ok && code == 2,
        &format!("bare `run` exits 2 with the usage error, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("run -- <cmd...>") && combined.contains("run --cmd"),
        "the bare-run error lists the two ad-hoc forms",
    )?;
    expect(
        !combined.contains("run <name>") && !combined.contains("run --app"),
        &format!("the retired start forms are no longer listed: {combined:?}"),
    )?;
    // `run --app <x>` is intercepted pre-clap with exit 2: `--app` was
    // removed, and the hint names its successor `--name`.
    let (ok, code, combined) = cli_try_raw(bin, &["run", "--app", "x"])?;
    expect(
        !ok && code == 2,
        &format!("`run --app x` is rejected with exit 2, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("--app") && combined.contains("--name"),
        &format!("the rejection names the removed flag and its successor: {combined:?}"),
    )?;
    // A client form is not intercepted: with the daemon still down it reports
    // unreachable (exit 3) instead of the interception (exit 2). A dead-port
    // config keeps this hermetic — the bare form would read the machine's
    // default config (/etc/appkeeper/daemon.toml), where a real daemon may be
    // listening and answering 404 instead.
    let dead_cfg = ws.root.join("daemon-dead.toml");
    // A config pointing at an endpoint nothing serves keeps this hermetic —
    // the bare form would read the machine's default config otherwise, where
    // a real daemon of this uid may be listening.
    std::fs::write(
        &dead_cfg,
        format!(
            "[daemon]\nsocket = {}\n",
            socket_toml_value(&ws.root.join("daemon-dead.sock"))
        ),
    )?;
    // `start <app>` is a client call (the old `run <name>` form moved here).
    let (ok, code, combined) = cli_try_cfg(bin, &dead_cfg, &["start", "web"])?;
    expect(
        !ok && code == 3,
        &format!("`start web` stays a client call (unreachable, exit 3), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("unreachable") && !combined.contains("daemon form of `run`"),
        "`start <app>` is not caught by the daemon-form guard",
    )?;
    let (ok, code, combined) = cli_try_cfg(bin, &dead_cfg, &["run", "--cmd", "true"])?;
    expect(
        !ok && code == 3,
        &format!(
            "ad-hoc `run --cmd` is a client call (unreachable, exit 3), got {code}: {combined:?}"
        ),
    )?;
    expect(
        combined.contains("unreachable") && !combined.contains("daemon form of `run`"),
        "the ad-hoc run form is not caught by the daemon-form guard",
    )?;
    // control-plane spec「daemon shutdown 停机」: with the daemon down the
    // client contract is exit 3 (never a silent success).
    let (ok, code, combined) = cli_try(bin, ws, &["daemon", "shutdown"])?;
    expect(
        !ok && code == 3,
        &format!("offline `daemon shutdown` exits 3, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("unreachable"),
        "offline `daemon shutdown` reports the daemon unreachable",
    )?;

    step("G0c4b. the old `daemon --config <path>` ExecStart is intercepted with the unit hint");
    // service-registration spec「旧 unit 升级后拉起失败并给自救提示」: the
    // pre-change systemd ExecStart / Windows binPath signature must fail with
    // exit 2 AND name `ak daemon install --force --now`. Raw argv (the unit
    // line verbatim), both flag positions plus the old `--service` binPath.
    for args in [
        &["daemon", "--config", cfg.to_str().unwrap()][..],
        &["daemon", "-c", cfg.to_str().unwrap()][..],
        &["-c", cfg.to_str().unwrap(), "daemon"][..],
        &[
            "daemon",
            "--config",
            cfg.to_str().unwrap(),
            "--service",
            "ak",
        ][..],
    ] {
        let (ok, code, combined) = cli_try_raw(bin, args)?;
        expect(
            !ok && code == 2,
            &format!("{args:?} exits 2, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("ak daemon install --force --now"),
            &format!("{args:?} names the unit regeneration command: {combined:?}"),
        )?;
        for sub in ["start", "install", "uninstall", "shutdown"] {
            expect(
                combined.contains(sub),
                &format!("{args:?} still lists the {sub} subcommand: {combined:?}"),
            )?;
        }
    }

    step("G0c5. `daemon install`/`uninstall` refuse non-root and touch no unit file");
    // service-registration spec「安装需要 root 权限」: non-root fails, names
    // root, and produces no file / systemd change. Root cannot exercise the
    // refusal branch, so the check skips there (CI/dev may run either way).
    if cfg!(unix) && current_uid_e2e() != 0 {
        let unit = ws
            .root
            .join(format!("ak-review-{}.service", std::process::id()));
        let unit_s = unit.to_str().unwrap().to_string();
        for verb in ["install", "uninstall"] {
            let (ok, code, combined) =
                cli_try(bin, ws, &["daemon", verb, "--unit-file", unit_s.as_str()])?;
            expect(
                !ok && code != 0,
                &format!("non-root `daemon {verb}` fails, got {code}: {combined:?}"),
            )?;
            expect(
                combined.contains("root"),
                &format!("the {verb} refusal says root is required: {combined:?}"),
            )?;
            expect(
                !unit.exists(),
                &format!("non-root `daemon {verb}` wrote no unit file"),
            )?;
        }
        // A name that is not a legal systemd unit file fails BEFORE the root
        // check and before any write (same requirement).
        let bad = ws.root.join("ak-review-bad.txt");
        let (ok, _code, combined) = cli_try(
            bin,
            ws,
            &["daemon", "install", "--unit-file", bad.to_str().unwrap()],
        )?;
        expect(
            !ok && combined.contains("invalid unit file"),
            &format!("an illegal unit file name is refused: {combined:?}"),
        )?;
        expect(!bad.exists(), "the illegal unit file was not created")?;
        // Platform misuse: `--name` is Windows-only (Linux names units with
        // --unit-file) and must fail without side effects.
        let (ok, _code, combined) = cli_try(bin, ws, &["daemon", "install", "--name", "ak"])?;
        expect(
            !ok && combined.contains("only supported on Windows"),
            &format!("`--name` on Linux is refused with the platform note: {combined:?}"),
        )?;
    } else {
        println!("    skip: root (or non-unix) — the non-root refusal is unreachable");
    }

    step("G0c6. bare `ak` prints the full help and exits 0 without starting a daemon");
    // control-plane spec「裸 ak 输出 help」+ the five removed verbs stay gone.
    let (ok, code, combined) = cli_try_raw(bin, &[])?;
    expect(
        ok && code == 0,
        &format!("bare `ak` exits 0, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("Usage: ak"),
        &format!("bare `ak` prints the usage line: {combined:?}"),
    )?;
    for sub in ["daemon", "run", "ps", "compose", "start", "stop"] {
        expect(
            combined.contains(&format!("\n  {sub} ")),
            &format!("the help lists the {sub} subcommand: {combined:?}"),
        )?;
    }
    // The removed verbs must not appear as subcommand lines (design D7).
    for gone in ["status", "list", "shutdown", "add", "service", "reload"] {
        expect(
            !combined.contains(&format!("\n  {gone} ")),
            &format!("the help no longer lists the removed `{gone}` verb: {combined:?}"),
        )?;
    }
    // The usage examples ride at the end of the top-level help: daemon start
    // → standalone run → one program → whole app (unified target grammar).
    for example in [
        "ak daemon start",
        "ak run -- npx serve",
        "ak start npx",
        "ak stop gateway/all",
    ] {
        expect(
            combined.contains(example),
            &format!("the help ends with the {example:?} example: {combined:?}"),
        )?;
    }
    expect(
        !socket_health_ok(&ws.control_socket),
        "bare `ak` did not start a daemon",
    )?;

    step("G0d. a relative daemon.log_dir fails validate AND refuses daemon startup");
    let bad_cfg = ws.root.join("daemon-bad.toml");
    std::fs::write(&bad_cfg, "[daemon]\nlog_dir = \"logs\"\n")?;
    let (ok, _code, combined) = cli_try_cfg(bin, &bad_cfg, &["validate"])?;
    expect(!ok, "validate with a relative log_dir fails")?;
    expect(
        combined.contains("daemon.log_dir") && combined.contains("absolute"),
        "the error names daemon.log_dir and demands an absolute path",
    )?;
    // The daemon itself must refuse to boot on that config (fast, non-zero).
    let out = std::fs::File::create(ws.root.join("bad-daemon.out.log"))?;
    let err = out.try_clone()?;
    let mut child = Command::new(bin)
        .arg("--config")
        .arg(&bad_cfg)
        .args(["daemon", "start", "--foreground"])
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .context("spawn daemon with relative log_dir")?;
    let mut refused = false;
    for _ in 0..50 {
        match child.try_wait()? {
            Some(st) => {
                refused = !st.success();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    if !refused {
        let _ = child.kill();
        let _ = child.wait();
    }
    expect(
        refused,
        "the daemon exits non-zero instead of starting (relative log_dir)",
    )?;
    let refusal = std::fs::read_to_string(ws.root.join("bad-daemon.out.log"))?;
    expect(
        refusal.contains("daemon.log_dir") && refusal.contains("absolute"),
        "the startup refusal names daemon.log_dir and the fix",
    )?;

    step("G0d2. an unknown [webui] key fails validate (whole-config rejection)");
    let bad_webui = ws.root.join("daemon-webui-bad.toml");
    std::fs::write(&bad_webui, "[webui]\nauth = true\n")?;
    let (ok, _code, combined) = cli_try_cfg(bin, &bad_webui, &["validate"])?;
    expect(!ok, "validate rejects an unknown [webui] key")?;
    expect(
        combined.contains("auth") && combined.contains("unknown field"),
        "the error names the unknown field: {combined:?}",
    )?;

    // guard-remove-until-stopped: removal is a daemon-executed action, so with
    // the control plane down it exits 3 and touches nothing — no implicit
    // daemon pull-up, no local registry deletion (the old offline direct
    // delete is gone). The record is then cleared by the harness itself so
    // the daemon pass starts clean.
    step("G0d3. offline `remove` exits 3 and leaves the registration untouched");
    let record = ws.root.join("apps/offline-demo.toml");
    expect(
        record.is_file(),
        "the offline registration exists before the attempt",
    )?;
    let (ok, code, combined) = cli_try(bin, ws, &["remove", "offline-demo/all"])?;
    expect(
        !ok && code == 3,
        &format!("offline remove exits 3, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("unreachable"),
        &format!("the failure names the unreachable daemon: {combined:?}"),
    )?;
    expect(
        record.is_file(),
        "the offline remove did not delete the registration locally",
    )?;
    expect(
        !socket_health_ok(&ws.control_socket),
        "no daemon was implicitly pulled up by the remove attempt",
    )?;
    // Harness cleanup (not a product assertion): drop the record on disk.
    std::fs::remove_file(&record)?;
    Ok(())
}

// -- config subcommand pass (add-config-subcommand) -------------------------------

/// Offline scenarios for `ak config` (runs BEFORE the daemon exists, so
/// write actions report the offline note). Uses its own config paths under
/// `cfgcmd/` so the workspace's daemon.toml stays untouched for the daemon
/// pass. Covers: init → get defaults → set → get file values → illegal sets
/// rejected with the file unchanged → delete falls back to defaults →
/// idempotent delete → unknown-key delete rejected → init-overwrite rejected
/// → set on a missing file refused → sample not scanned as an app →
/// `config --edit` through a fake $EDITOR (valid + invalid).
fn config_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    let dir = ws.root.join("cfgcmd");
    let cfg = dir.join("daemon.toml");

    step("K1. config --init creates defaults + comments + app dir + sample");
    let out = cli_cfg(bin, &cfg, &["config", "--init"])?;
    expect(cfg.is_file(), "daemon.toml created")?;
    let text = std::fs::read_to_string(&cfg)?;
    for key in [
        "log_level",
        "log_dir",
        "monitor_interval",
        "socket",
        "log_buffer_size",
        "app_dir",
    ] {
        expect(
            text.contains(key),
            &format!("the template renders the known key {key}"),
        )?;
    }
    // unix-socket-control-plane removed the bind keys; tcp-control-endpoint
    // brought `auth_token` back as a COMMENTED template line (only the tcp://
    // form takes it) — so it must exist as a comment but never as a live key.
    for removed in ["host", "port = "] {
        expect(
            !text.contains(&format!("{removed} =")),
            &format!("the removed key {removed} is not rendered as a live key"),
        )?;
    }
    expect(
        text.contains("# auth_token = \"change-me\"") && text.contains("ONLY for the tcp:// form"),
        "auth_token is a commented template line with the tcp:// shape note",
    )?;
    expect(
        !text.contains("\nauth_token = "),
        "auth_token is not rendered as a live (uncommented) key",
    )?;
    expect(
        if cfg!(unix) {
            text.contains("socket = \"/run/appkeeper/") && text.contains("/ak.sock")
        } else {
            // single-quoted TOML literal: backslashes survive unescaped
            text.contains(r"socket = '\\.\pipe\ak-")
        },
        "the socket default is rendered (platform endpoint)",
    )?;
    expect(
        text.contains("[app-default]") && text.contains("restart = \"always\""),
        "the [app-default] template section carries an explicit restart = \"always\"",
    )?;
    expect(
        dir.join("app.d").is_dir(),
        "the app registry dir is created",
    )?;
    let sample = dir.join("app.d/example.toml.sample");
    expect(sample.is_file(), "example.toml.sample is created")?;
    expect(out.contains("next:"), "init prints the next-step hint")?;
    expect(
        text.contains("log_buffer_size = \"2MB\""),
        "the template renders log_buffer_size with the built-in default 2MB",
    )?;
    expect(
        !text.contains("log_buffer_lines"),
        "the removed line-based buffer key is not rendered",
    )?;

    step("K2. config --get: defaults for unset keys, bare value / key=value");
    let out = cli_cfg(bin, &cfg, &["config", "--get", "socket"])?;
    expect(
        default_socket_matches(&out),
        &format!("a single key prints the bare platform default: {out:?}"),
    )?;
    let out = cli_cfg(
        bin,
        &cfg,
        &["config", "--get", "socket", "--get", "log_level"],
    )?;
    expect(
        out.contains("socket=/run/appkeeper/") && out.contains("log_level=info")
            || (cfg!(windows) && out.contains(r"socket=\\.\pipe\ak-")),
        &format!("multiple keys print key=value lines: {out:?}"),
    )?;
    // configuration「日志缓冲字节上限配置」: an unset key falls back to the
    // built-in size string, not a made-up byte count.
    let unset_buf = ws.root.join("cfgcmd-no-buffer.toml");
    std::fs::write(&unset_buf, "[daemon]\nlog_level = \"info\"\n")?;
    let out = cli_cfg(bin, &unset_buf, &["config", "--get", "log_buffer_size"])?;
    expect(
        out.trim() == "2MB",
        &format!("an unset log_buffer_size prints the built-in 2MB default: {out:?}"),
    )?;

    step("K3. config --init refuses to overwrite an existing config");
    let before = std::fs::read_to_string(&cfg)?;
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["config", "--init"])?;
    expect(
        !ok && code == 2,
        &format!("init over an existing file exits 2, got {code}"),
    )?;
    expect(
        combined.contains("already exists"),
        "the error explains the refusal",
    )?;
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "the existing config was not touched",
    )?;

    step("K4. config --set writes strong-typed keys (offline note printed)");
    // Point the config at an endpoint nothing serves first: the reload-hint
    // probe reads the pre-modification config, and the built-in default
    // (/run/appkeeper/<uid>/ak.sock) may be served by a real daemon of this
    // uid on this host (which would flip the note online).
    let dead_socket = ws.root.join("cfgcmd-dead.sock");
    cli_cfg(
        bin,
        &cfg,
        &[
            "config",
            "--set",
            &format!("socket={}", dead_socket.display()),
        ],
    )?;
    let out = cli_cfg(
        bin,
        &cfg,
        &[
            "config",
            "--set",
            "monitor_interval=2.5",
            "--set",
            "log_level=debug",
        ],
    )?;
    expect(
        out.contains("monitor_interval"),
        "set reports the written keys: {out}",
    )?;
    expect(
        out.contains("offline"),
        "the offline note says the change takes effect at next start",
    )?;
    expect(
        out.contains("set monitor_interval = 2.5") && out.contains("set log_level = debug"),
        "set prints the written keys with their new values",
    )?;
    let out = cli_cfg(bin, &cfg, &["config", "--get", "socket"])?;
    expect(
        out.trim() == dead_socket.display().to_string(),
        "the file value wins over the default",
    )?;
    let out = cli_cfg(bin, &cfg, &["config", "--get", "log_level"])?;
    expect(out.trim() == "debug", "log_level was written")?;
    cli_cfg(bin, &cfg, &["config", "--set", "log_buffer_size=3MB"])?;
    let out = cli_cfg(bin, &cfg, &["config", "--get", "log_buffer_size"])?;
    expect(
        out.trim() == "3MB",
        &format!("the written size string round-trips through --get: {out:?}"),
    )?;

    step("K5. --set keeps comments, key order and untouched values");
    std::fs::write(
        &cfg,
        "# my header\n[daemon]\n# keep me\nlog_level = \"info\"\nlog_buffer_size = \"7KB\" # count\nsocket = \"/tmp/old.sock\" # trailing\n",
    )?;
    cli_cfg(bin, &cfg, &["config", "--set", "socket=/tmp/new.sock"])?;
    let text = std::fs::read_to_string(&cfg)?;
    for snippet in [
        "# my header",
        "# keep me",
        "log_level = \"info\"",
        "log_buffer_size = \"7KB\" # count",
    ] {
        expect(
            text.contains(snippet),
            &format!("untouched content survives: {snippet:?}"),
        )?;
    }
    expect(
        text.contains("socket = \"/tmp/new.sock\" # trailing"),
        "the touched key's trailing comment survives",
    )?;

    step("K6. illegal sets are rejected with the file unchanged");
    let before = std::fs::read_to_string(&cfg)?;
    // Over-long endpoint: unix's sun_path budget (107) vs the Windows pipe
    // name budget (MAX_PATH, 260) — each platform rejects past its own cap.
    let overlong = if cfg!(unix) {
        format!("socket=/tmp/{}/ak.sock", "x".repeat(200))
    } else {
        format!(r"socket=\\.\pipe\{}", "x".repeat(300))
    };
    for bad in [
        "socket=", // empty: the transport gate rejects it
        &overlong, // over the endpoint length budget
        "foo=1",
        "log_level=verbose",
        "monitor_interval=0",
        "log_buffer_size=0",     // must be > 0
        "log_buffer_size=2TB",   // unknown unit
        "log_dir=relative/logs", // parses, fails whole-config validation
    ] {
        let (ok, code, _combined) = cli_try_cfg(bin, &cfg, &["config", "--set", bad])?;
        expect(
            !ok && code == 2,
            &format!("--set {bad} is rejected with exit 2"),
        )?;
    }
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "rejected sets leave the file byte-identical",
    )?;

    step("K6b. removed keys are refused with the replacement named (D7)");
    for removed in ["port=8080", "host=127.0.0.1"] {
        let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["config", "--set", removed])?;
        expect(
            !ok && code == 2,
            &format!("--set {removed} exits 2 (the key is removed)"),
        )?;
        expect(
            combined.contains("removed") && combined.contains("socket"),
            "the error names the removal and the socket replacement: {combined:?}",
        )?;
    }
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "the removed-key sets left the file byte-identical",
    )?;
    // The old line-based log buffer key is refused by every config action
    // and points at its replacement (configuration: 旧键被拒绝).
    for action in [
        vec!["config", "--set", "log_buffer_lines=2000"],
        vec!["config", "--get", "log_buffer_lines"],
        vec!["config", "--delete", "log_buffer_lines"],
    ] {
        let (ok, code, combined) = cli_try_cfg(bin, &cfg, &action)?;
        expect(
            !ok && code == 2,
            &format!("{action:?} is refused for the removed buffer key: {code} {combined}"),
        )?;
        expect(
            combined.contains("log_buffer_lines") && combined.contains("log_buffer_size"),
            &format!(
                "the error names the removal and the log_buffer_size replacement: {combined:?}"
            ),
        )?;
    }
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "the removed buffer-key actions left the file byte-identical",
    )?;
    // tcp-control-endpoint: `auth_token` is a conditional key again. On a
    // path-form socket the write parses, but whole-config validation refuses
    // the combination — exit 2, the fix named, file unchanged.
    {
        let (ok, code, combined) =
            cli_try_cfg(bin, &cfg, &["config", "--set", "auth_token=legacy"])?;
        expect(
            !ok && code == 2,
            &format!("--set auth_token on a path-form socket exits 2, got {code}"),
        )?;
        expect(
            combined.contains("auth_token") && combined.contains("tcp://"),
            &format!("the combination error names auth_token and the tcp:// form: {combined:?}"),
        )?;
        expect(
            std::fs::read_to_string(&cfg)? == before,
            "the refused auth_token set left the file byte-identical",
        )?;
    }
    // A config file that still carries the dead keys fails validate outright.
    let legacy = ws.root.join("cfgcmd-legacy.toml");
    std::fs::write(
        &legacy,
        "[daemon]\nhost = \"127.0.0.1\"\nport = 7310\nauth_token = \"x\"\n",
    )?;
    let (ok, _code, combined) = cli_try_cfg(bin, &legacy, &["validate"])?;
    expect(
        !ok && combined.contains("removed"),
        "a legacy config with host/port fails validate: {combined:?}",
    )?;
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "the live config was untouched by the legacy checks",
    )?;
    // The removed line-based log buffer key fails validate outright and names
    // its replacement (configuration: 旧键被拒绝).
    let legacy_buf = ws.root.join("cfgcmd-legacy-buffer.toml");
    std::fs::write(&legacy_buf, "[daemon]\nlog_buffer_lines = 1000\n")?;
    let (ok, _code, combined) = cli_try_cfg(bin, &legacy_buf, &["validate"])?;
    expect(
        !ok,
        &format!("a daemon config with log_buffer_lines fails validate: {combined:?}"),
    )?;
    expect(
        combined.contains("log_buffer_lines") && combined.contains("log_buffer_size"),
        &format!("the validate error names the removed key and its replacement: {combined:?}"),
    )?;

    step("K7. --set on a missing file is refused with the --init hint");
    let fresh = ws.root.join("cfgcmd-fresh.toml");
    let (ok, code, combined) =
        cli_try_cfg(bin, &fresh, &["config", "--set", "socket=/tmp/ak.sock"])?;
    expect(
        !ok && code == 2,
        &format!("set without a config exits 2, got {code}"),
    )?;
    expect(
        combined.contains("config --init"),
        "the error points at `ak config --init`",
    )?;
    expect(!fresh.exists(), "nothing was created by the refused set")?;

    step("K8. --delete removes the key, the default applies again");
    cli_cfg(bin, &cfg, &["config", "--delete", "socket"])?;
    let out = cli_cfg(bin, &cfg, &["config", "--get", "socket"])?;
    expect(
        default_socket_matches(&out),
        "the deleted key answers with the platform default",
    )?;
    let text = std::fs::read_to_string(&cfg)?;
    expect(!text.contains("socket ="), "the socket line is gone")?;
    expect(
        text.contains("log_buffer_size = \"7KB\" # count"),
        "untouched keys survive the delete",
    )?;

    step("K9. --delete of an absent key is an idempotent success");
    let before = std::fs::read_to_string(&cfg)?;
    let out = cli_cfg(bin, &cfg, &["config", "--delete", "socket"])?;
    expect(
        out.contains("no change"),
        "the output explains nothing changed",
    )?;
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "the file was not rewritten",
    )?;

    step("K10. unknown keys/tables are refused");
    for bad in ["foo", "daemon.nope", "webui.theme", "webui.listen.x"] {
        let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["config", "--delete", bad])?;
        expect(!ok && code == 2, &format!("--delete {bad} exits 2"))?;
        expect(
            combined.contains("unknown"),
            "the error says the key/table is unknown",
        )?;
    }
    expect(
        std::fs::read_to_string(&cfg)? == before,
        "rejected deletes leave the file unchanged",
    )?;

    // K16: webui keys ride the same engine (config-driven-webui).
    step("K16a. --set webui.listen writes a [webui] section; illegal listen is refused");
    let (ok, code, combined) =
        cli_try_cfg(bin, &cfg, &["config", "--set", "webui.listen=not-an-addr"])?;
    expect(!ok && code == 2, "an illegal listen exits 2 untouched")?;
    expect(
        combined.contains("webui.listen") && std::fs::read_to_string(&cfg)? == before,
        "the error names webui.listen and the file is byte-identical",
    )?;
    let out = cli_cfg(
        bin,
        &cfg,
        &["config", "--set", "webui.listen=127.0.0.1:19877"],
    )?;
    expect(out.contains("webui.listen"), "set reports the written key")?;
    let text = std::fs::read_to_string(&cfg)?;
    expect(
        text.contains("[webui]") && text.contains("listen = \"127.0.0.1:19877\""),
        "the [webui] section was created with the listen value",
    )?;

    step("K16b. --get webui.listen answers the file value; default when unset");
    let out = cli_cfg(bin, &cfg, &["config", "--get", "webui.listen"])?;
    expect(out.trim() == "127.0.0.1:19877", "get reads the section")?;
    let other = dir.join("daemon-empty.toml");
    std::fs::write(&other, "[daemon]\nlog_buffer_size = \"500KB\"\n")?;
    let out = cli_cfg(bin, &other, &["config", "--get", "webui.listen"])?;
    expect(
        out.trim() == "127.0.0.1:9877",
        "an absent section answers the built-in default",
    )?;

    step("K16c. --delete webui removes the whole section (console off)");
    let out = cli_cfg(bin, &cfg, &["config", "--delete", "webui"])?;
    let text = std::fs::read_to_string(&cfg)?;
    expect(!text.contains("[webui]"), "the section is gone")?;
    expect(out.contains("webui"), "delete reports the removed table")?;
    // Idempotent second delete of the absent table.
    let (ok, code, _) = cli_try_cfg(bin, &cfg, &["config", "--delete", "webui"])?;
    expect(
        ok && code == 0,
        "an absent table delete is an idempotent success",
    )?;

    step("K11. config --edit through a fake $EDITOR (valid + invalid)");
    // Compile-time gating (not `cfg!`): the body uses std::os::unix, which
    // does not exist in the Windows build of this crate.
    #[cfg(unix)]
    {
        let script = dir.join("fake-editor.sh");
        // Valid edit: the config passes validation afterwards.
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '[daemon]\\nsocket = \"/tmp/ak-xtask-edit.sock\"\\n' > \"$1\"\n",
        )?;
        chmod_exec(&script)?;
        let out = Command::new(bin)
            .env("EDITOR", &script)
            .arg("--config")
            .arg(&cfg)
            .args(["config", "--edit"])
            .output()
            .context("run config --edit (valid)")?;
        expect(out.status.success(), "a valid edit exits 0")?;
        let out = cli_cfg(bin, &cfg, &["config", "--get", "socket"])?;
        expect(
            out.trim() == "/tmp/ak-xtask-edit.sock",
            "the edited value is effective",
        )?;
        // Invalid edit: exit 2 and the file keeps the editor's content.
        std::fs::write(&script, "#!/bin/sh\nprintf 'bogus_field = 1\\n' > \"$1\"\n")?;
        let out = Command::new(bin)
            .env("EDITOR", &script)
            .arg("--config")
            .arg(&cfg)
            .args(["config", "--edit"])
            .output()
            .context("run config --edit (invalid)")?;
        expect(
            out.status.code() == Some(2),
            &format!(
                "an invalid edit result exits 2, got {:?}",
                out.status.code()
            ),
        )?;
        let text = std::fs::read_to_string(&cfg)?;
        expect(
            text.contains("bogus_field"),
            "the file keeps the editor's content (no rollback)",
        )?;
        // Restore a legal config for the following scenario.
        std::fs::write(&cfg, "[daemon]\nsocket = \"/tmp/ak-xtask-edit.sock\"\n")?;
    }
    #[cfg(not(unix))]
    println!("    (windows: the fake-EDITOR edit scenario requires unix; skipping)");

    step("K12. example.toml.sample is not scanned as an app");
    let out = cli_cfg(bin, &cfg, &["ps", "--all"])?;
    expect(
        out.contains("no programs"),
        "the init-produced app_dir lists no apps (.sample ignored)",
    )?;

    step("K13. bare `ak config` prints the action usage and exits 0");
    let out = cli_cfg(bin, &cfg, &["config"])?;
    for flag in ["--set", "--get", "--delete", "--edit", "--init", "--reload"] {
        expect(
            out.contains(flag),
            &format!("the usage mentions {flag}: {out}"),
        )?;
    }

    step("K14. unknown --get key exits 2; --delete on a missing file points at --init");
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["config", "--get", "foo"])?;
    expect(!ok && code == 2, &format!("--get foo exits 2, got {code}"))?;
    expect(
        combined.contains("unknown"),
        "the error names the key as unknown",
    )?;
    // refine-cli-verbs 1.3: `--reload` conflicts with `--get` and `--init`
    // (usage error, exit 2) — it is a daemon action, not a read/init one.
    for combo in [
        &["config", "--reload", "--get", "socket"][..],
        &["config", "--reload", "--init"][..],
    ] {
        let (ok, code, combined) = cli_try_cfg(bin, &cfg, combo)?;
        expect(
            !ok && code == 2,
            &format!("{combo:?} is a usage error with exit 2, got {code}: {combined:?}"),
        )?;
    }
    // Offline, `--reload` is daemon-first: exit 3 (no implicit pull-up).
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["config", "--reload"])?;
    expect(
        !ok && code == 3,
        &format!("offline `config --reload` exits 3, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("unreachable"),
        "offline `config --reload` reports the daemon unreachable",
    )?;
    // The retired top-level verb is an unknown subcommand (exit 2).
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["reload"])?;
    expect(
        !ok && code == 2,
        &format!("`ak reload` is an unknown subcommand (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("unrecognized subcommand"),
        &format!("`ak reload` reports an unrecognized subcommand: {combined:?}"),
    )?;
    let missing = ws.root.join("cfgcmd-missing.toml");
    let (ok, code, combined) = cli_try_cfg(bin, &missing, &["config", "--delete", "socket"])?;
    expect(
        !ok && code == 2,
        &format!("delete without a config exits 2, got {code}"),
    )?;
    expect(
        combined.contains("config --init"),
        "the error points at `ak config --init`",
    )?;
    expect(
        !missing.exists(),
        "nothing was created by the refused delete",
    )?;

    step("K15. $VISUAL wins over $EDITOR for config --edit");
    #[cfg(unix)]
    {
        let visual = dir.join("visual-editor.sh");
        let editor = dir.join("env-editor.sh");
        std::fs::write(
            &visual,
            "#!/bin/sh\nprintf '[daemon]\\nsocket = \"/tmp/ak-xtask-visual.sock\"\\n' > \"$1\"\n",
        )?;
        std::fs::write(
            &editor,
            "#!/bin/sh\nprintf '[daemon]\\nsocket = \"/tmp/ak-xtask-editor.sock\"\\n' > \"$1\"\n",
        )?;
        for s in [&visual, &editor] {
            chmod_exec(s)?;
        }
        let out = Command::new(bin)
            .env("VISUAL", &visual)
            .env("EDITOR", &editor)
            .arg("--config")
            .arg(&cfg)
            .args(["config", "--edit"])
            .output()
            .context("run config --edit with both $VISUAL and $EDITOR")?;
        expect(out.status.success(), "the edit through $VISUAL exits 0")?;
        let out = cli_cfg(bin, &cfg, &["config", "--get", "socket"])?;
        expect(
            out.trim() == "/tmp/ak-xtask-visual.sock",
            &format!("$VISUAL won over $EDITOR (visual.sock, not editor.sock): {out:?}"),
        )?;
    }
    #[cfg(not(unix))]
    println!("    (windows: the $VISUAL-precedence scenario requires unix; skipping)");
    Ok(())
}

// -- CLI pass -------------------------------------------------------------------

fn cli_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    // Sanity: both apps up.
    let web_pid = wait_running(ws, "web")?;
    let worker_pid = wait_running(ws, "worker")?;
    wait_running(ws, "job")?;

    step("E. no-change apply is idempotent (exit 0, no restarts)");
    let out = cli(bin, ws, &["apply"])?;
    expect(out.contains("no changes"), "empty apply reports no changes")?;
    expect(pid_of(ws, "web")? == Some(web_pid), "web was not touched")?;

    step("A. disk edit only enters pending (no process action)");
    std::fs::write(
        ws.root.join("app-alpha").join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n\n[program.worker]\ncommand = \"sleep 200000\"\nstartsecs = 0.2\n",
    )?;
    // Periodic detection window (monitor_interval 0.5s).
    std::thread::sleep(Duration::from_secs(2));
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    let progs = v
        .get("programs")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    expect(
        progs.len() == 1 && progs[0].get("program").and_then(|p| p.as_str()) == Some("worker"),
        "periodic detect published worker as changed (no manual reload)",
    )?;
    expect(
        pid_of(ws, "worker")? == Some(worker_pid),
        "worker still runs the old definition",
    )?;
    let out = cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains("worker") && out.contains("run `ak apply`"),
        "reload prints a preview, applies nothing",
    )?;
    expect(
        pid_of(ws, "worker")? == Some(worker_pid),
        "reload left worker alone",
    )?;
    // refine-cli-verbs: the shared `ps` renderer carries the PENDING column
    // and the tail summary rows; the changed program is marked.
    let table = cli(bin, ws, &["ps"])?;
    expect(
        table.contains("PENDING"),
        &format!("ps carries the PENDING column: {table:?}"),
    )?;
    let row_of = |text: &str, name: &str| -> String {
        text.lines()
            .find(|l| l.split_whitespace().next() == Some(name))
            .unwrap_or("")
            .to_string()
    };
    expect(
        row_of(&table, "worker").contains("changed"),
        &format!("the pending worker is marked changed: {table:?}"),
    )?;
    expect(
        table.contains("pending: run `ak apply` to apply"),
        &format!("the table ends with the apply hint: {table:?}"),
    )?;

    step("B. scoped apply leaves other apps untouched");
    // Give beta a pending change too (the description stays so the later
    // `ps` DESCRIPTION assertion has a registry value to read).
    std::fs::write(
        ws.root.join("app-beta").join(DECLARATION_FILE),
        "[app]\ndesc = \"beta app\"\nrestart = \"always\"\n\n[program.job]\ncommand = \"sleep 300000\"\nstartsecs = 0.2\n",
    )?;
    let job_pid = pid_of(ws, "job")?.expect("job running");
    std::thread::sleep(Duration::from_secs(2));
    let out = cli(bin, ws, &["apply", "alpha/all"])?;
    expect(
        out.contains("update-and-restart"),
        "alpha apply rebuilt+restarted the changed worker",
    )?;
    let new_worker = wait_running(ws, "worker")?;
    expect(new_worker != worker_pid, "worker restarted (pid changed)")?;
    expect(
        pid_of(ws, "job")? == Some(job_pid),
        "beta job untouched by alpha-scoped apply",
    )?;
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    let progs = v
        .get("programs")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    expect(
        progs.len() == 1 && progs[0].get("program").and_then(|p| p.as_str()) == Some("job"),
        "beta's pending survived the alpha apply",
    )?;
    // refine-cli-verbs: the applied program loses its PENDING marker while
    // beta's still carries one.
    let table = cli(bin, ws, &["ps"])?;
    let row_of = |name: &str| -> String {
        table
            .lines()
            .find(|l| l.split_whitespace().next() == Some(name))
            .unwrap_or("")
            .to_string()
    };
    expect(
        !row_of("worker").contains("changed"),
        &format!("the applied worker is no longer marked: {table:?}"),
    )?;
    expect(
        row_of("job").contains("changed"),
        &format!("beta's pending job stays marked: {table:?}"),
    )?;

    step("B2. shell pending + scoped apply mirror the CLI with real pending");
    let out = cli(bin, ws, &["shell", "-e", "pending"])?;
    expect(
        out.contains("pending changes") && out.contains("job"),
        "shell pending lists the changed program",
    )?;
    let out = cli(bin, ws, &["shell", "-e", "apply beta/all"])?;
    expect(
        out.contains("update-and-restart") && out.contains("job"),
        "shell scoped apply reports the per-program result",
    )?;
    wait_running(ws, "job")?;

    step("C. --restart restarts unchanged programs but keeps user-stopped ones");
    cli(bin, ws, &["stop", "alpha", "web"])?;
    let out = cli(bin, ws, &["apply", "--restart"])?;
    expect(
        out.contains("restarted (--restart)"),
        "--restart restarted unchanged programs",
    )?;
    expect(
        out.contains("keep-stopped"),
        "--restart reported the user-stopped program as kept",
    )?;
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/programs/web")?)?;
    expect(
        v.get("state").and_then(|s| s.as_str()) == Some("stopped"),
        "user-stopped web stayed stopped under --restart",
    )?;
    // job (unchanged, running) was restarted by --restart; catch its new pid.
    let job2 = pid_of(ws, "job")?;
    expect(
        job2.is_some() && job2 != Some(job_pid),
        "job was restarted by --restart",
    )?;

    step("D. online compose enters pending and starts on apply");
    let gamma = ws.root.join("app-gamma");
    std::fs::create_dir_all(&gamma)?;
    std::fs::write(
        gamma.join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.gamma]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let out = cli(
        bin,
        ws,
        &["compose", gamma.to_str().unwrap(), "--name", "gamma"],
    )?;
    expect(
        out.contains("registration is pending"),
        "compose sync reports pending (not immediate start)",
    )?;
    expect(
        pid_of(ws, "gamma")?.is_none(),
        "gamma not started before apply",
    )?;
    // control-plane spec: online `ps` is the projection only; `ps --all` adds
    // the registered-but-not-applied app to the full view; `--out json`
    // carries the same registry array under `registry`. Plain `ps` may name
    // the pending app in the tail summary (refine-cli-verbs PENDING column),
    // but it must have no row for it.
    let plain = cli(bin, ws, &["ps"])?;
    expect(
        !plain
            .lines()
            .any(|l| l.split_whitespace().next() == Some("gamma")),
        &format!("plain `ps` has no row for an unloaded program: {plain:?}"),
    )?;
    expect(
        plain.contains("pending: app[gamma] registered (new)"),
        &format!("plain `ps` names the pending-added app in the summary: {plain:?}"),
    )?;
    // control-plane: the default view is the daemon projection only. A
    // dangling record in app_dir (which a local registry scan warns about)
    // must not leak into this read-only online query.
    #[cfg(unix)]
    {
        let dangling = ws.root.join("apps/dangling.toml");
        let _ = std::fs::remove_file(&dangling);
        std::os::unix::fs::symlink(ws.root.join("apps/no-such-target.toml"), &dangling)?;
        let (ok, code, combined) = cli_try(bin, ws, &["ps"])?;
        expect(
            ok && code == 0,
            &format!("plain `ps` succeeds with a dangling record present: {code} {combined:?}"),
        )?;
        expect(
            !combined.contains("dangling registration link"),
            &format!("plain `ps` does not scan the local registry: {combined:?}"),
        )?;
        let _ = std::fs::remove_file(&dangling);
    }
    let full = cli(bin, ws, &["ps", "--all"])?;
    expect(
        full.contains("gamma") && full.contains("not-applied"),
        &format!("`ps --all` lists the pending app as not-applied: {full:?}"),
    )?;
    // refine-cli-verbs: an unloaded registry row that is also pending-added
    // carries the PENDING marker in the full view (control-plane spec).
    let gamma_row = full
        .lines()
        .find(|l| l.split_whitespace().next() == Some("gamma"))
        .unwrap_or("");
    expect(
        gamma_row.contains("new"),
        &format!("`ps --all` marks the pending-added row new: {gamma_row:?}"),
    )?;
    expect(
        full.contains(&gamma.join(DECLARATION_FILE).display().to_string()),
        "the full view carries the app's config-body path",
    )?;
    let all_json = cli(bin, ws, &["ps", "--all", "--out", "json"])?;
    let all_v: serde_json::Value = serde_json::from_str(&all_json)?;
    expect(
        all_v["registry"]
            .as_array()
            .map(|a| {
                a.iter()
                    .any(|r| r["name"] == "gamma" && r["state"] == "not-applied")
            })
            .unwrap_or(false),
        &format!("`ps --all --out json` carries gamma under registry: {all_json:?}"),
    )?;
    let out = cli(bin, ws, &["apply"])?;
    expect(out.contains("gamma"), "apply picked the new app up")?;
    wait_running(ws, "gamma")?;

    step("shell: pending + apply single-command mode");
    let out = cli(bin, ws, &["shell", "-e", "pending"])?;
    expect(
        out.contains("no pending changes"),
        "shell pending is clean after full apply",
    )?;
    let out = cli(bin, ws, &["shell", "-e", "apply alpha/all"])?;
    expect(out.contains("no changes"), "shell scoped apply idempotent")?;

    scaffold_pass(bin, ws)?;

    // Re-sync disk with the running definitions so the browser pass starts
    // from a clean slate (worker currently runs sleep 200000 after step B).
    std::fs::write(
        ws.root.join("app-alpha").join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n\n[program.worker]\ncommand = \"sleep 200000\"\nstartsecs = 0.2\n",
    )?;
    wait_pending_empty(ws)
}

/// Scenario G (compose-process-scaffold): generate from an executable, apply,
/// regenerate, `--apply`, the `all` reserved word, and remove-file semantics.
fn scaffold_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    let sleep = find_sleep()?;
    let apps = ws.root.join("apps");

    step("G1. compose scaffold generates a real config with absolute paths");
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "abc",
            "--args",
            "100000",
            "--env",
            "AK_E2E=1",
        ],
    )?;
    expect(
        out.contains("generated"),
        "compose prints the generated file",
    )?;
    expect(
        out.contains("pending"),
        "online sync reports the pending registration",
    )?;
    expect(
        out.contains("changed"),
        "first generation is announced as changed",
    )?;
    // Full non-interactive summary (app-registry: 注册与再生成功后完整打印).
    expect(
        out.contains("app[abc]") && out.contains("program[abc]"),
        "summary names the app and the program",
    )?;
    expect(
        out.contains("command:") && out.contains(sleep.to_string_lossy().as_ref()),
        "summary prints the absolute command",
    )?;
    expect(
        out.contains("args:") && out.contains("100000"),
        "summary prints the args",
    )?;
    expect(
        out.contains("env:") && out.contains("AK_E2E=1"),
        "summary prints the env",
    )?;
    expect(out.contains("work_dir:"), "summary prints the work_dir")?;
    let abc_file = apps.join("abc.toml");
    expect(abc_file.is_file(), "apps/abc.toml is a real file")?;
    let abc_text = std::fs::read_to_string(&abc_file)?;
    expect(
        abc_text.contains("AK_E2E"),
        "env written into the generated file",
    )?;
    // toml emits Windows paths as single-quoted literal strings; accept both
    // quote styles when extracting the value.
    let wd = abc_text
        .split("work_dir")
        .nth(1)
        .and_then(|rest| {
            let open = rest.find(['"', '\''])?;
            let rest = &rest[open + 1..];
            rest.find(['"', '\'']).map(|end| &rest[..end])
        })
        .unwrap_or_default();
    expect(
        wd.starts_with('/') || (wd.len() > 2 && wd.as_bytes()[1] == b':'),
        &format!("work_dir in the file is absolute: {wd:?}"),
    )?;
    // Round-trip through config load: the generated file must validate and
    // the command must have been written as an absolute path. Validate the
    // whole registry: the single-path form derives the app name from the
    // parent directory, so it cannot address a record stored directly in
    // `app_dir` (a scaffolded `apps/abc.toml` declares `name = "abc"`).
    let generated = cli(bin, ws, &["validate"])?;
    expect(
        generated.contains("abc") && generated.contains("program(s)"),
        "generated config passes validate",
    )?;
    expect(
        generated.contains(sleep.to_string_lossy().as_ref()),
        "validated command is the absolute executable path",
    )?;
    expect(pid_of(ws, "abc")?.is_none(), "abc not started before apply")?;
    // `ps --all` scans app_dir and shows the scaffolded record like any other.
    let out = cli(bin, ws, &["ps", "--all"])?;
    expect(
        out.contains("abc"),
        "ps --all shows the scaffolded app name",
    )?;
    expect(
        out.contains("abc.toml"),
        "ps --all shows the scaffolded record path",
    )?;

    step("G2. apply abc starts the scaffolded program");
    let out = cli(bin, ws, &["apply", "abc/all"])?;
    expect(out.contains("abc"), "scoped apply picked up abc")?;
    let abc_pid = wait_running(ws, "abc")?;

    step("G3. identical re-compose reports no change");
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "abc",
            "--args",
            "100000",
            "--env",
            "AK_E2E=1",
        ],
    )?;
    expect(out.contains("no change"), "identical re-add is a no change")?;
    expect(
        pid_of(ws, "abc")? == Some(abc_pid),
        "no-change re-compose does not touch the running program",
    )?;

    step("G4. changed re-compose, a second pending app, then bare `apply` takes both");
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "abc",
            "--args",
            "200000",
        ],
    )?;
    expect(
        out.contains("changed") && out.contains("ak apply abc"),
        "changed re-compose points at the remedy",
    )?;
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "fox",
            "--args",
            "100000",
        ],
    )?;
    expect(out.contains("changed"), "fox first generation is changed")?;
    let out = cli(bin, ws, &["apply"])?;
    expect(out.contains("abc"), "bare `apply` applied abc's change")?;
    expect(
        out.contains("fox"),
        "bare `apply` also applied the other pending app (full-registry scope)",
    )?;
    let abc_pid2 = wait_running(ws, "abc")?;
    expect(abc_pid2 != abc_pid, "abc restarted with the new args")?;
    wait_running(ws, "fox")?;

    step("G5. compose --apply is one step and app-scoped (other pending survives)");
    // Give alpha a pending change; delta's app-scoped --apply must not touch it.
    let worker_before = pid_of(ws, "worker")?;
    std::fs::write(
        ws.root.join("app-alpha").join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n\n[program.worker]\ncommand = \"sleep 300000\"\nstartsecs = 0.2\n",
    )?;
    cli(bin, ws, &["config", "--reload"])?; // publish the pending preview
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "delta",
            "--apply",
        ],
    )?;
    expect(out.contains("generated"), "delta scaffold generated")?;
    expect(out.contains("-> start"), "apply result shows delta started")?;
    wait_running(ws, "delta")?;
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    let progs = v
        .get("programs")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    expect(
        progs
            .iter()
            .any(|p| p.get("program").and_then(|x| x.as_str()) == Some("worker")),
        "alpha's pending survived delta's app-scoped --apply",
    )?;
    expect(
        pid_of(ws, "worker")? == worker_before && worker_before.is_some(),
        "delta's --apply did not restart alpha's worker",
    )?;
    // Restore alpha's disk to the applied content so no pending leaks on.
    std::fs::write(
        ws.root.join("app-alpha").join(DECLARATION_FILE),
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n\n[program.worker]\ncommand = \"sleep 200000\"\nstartsecs = 0.2\n",
    )?;
    cli(bin, ws, &["config", "--reload"])?;
    wait_pending_empty(ws)?;

    step("G6. `--name all` is rejected (reserved apply-all keyword)");
    let (ok, _code, combined) = cli_try(
        bin,
        ws,
        &["compose", sleep.to_str().unwrap(), "--name", "all"],
    )?;
    expect(!ok, "compose --name all fails")?;
    expect(
        combined.contains("reserved"),
        "error explains the reserved word",
    )?;

    step("G7. remove is daemon-executed: live app refused, stop-then-remove is one step");
    // guard-remove-until-stopped: a live app may not be removed. abc is still
    // running here, so the guard answers 409 and NOTHING changes (no stop, no
    // file deletion, no apply).
    let abc_pid_before = pid_of(ws, "abc")?.expect("abc is running before the refusal");
    let (ok, code, combined) = cli_try(bin, ws, &["remove", "abc/all"])?;
    expect(!ok, &format!("remove of a live app fails, got {code}"))?;
    expect(
        combined.contains("still has live program(s)") && combined.contains("ak stop abc"),
        &format!("the conflict names the blockers and the remedy: {combined:?}"),
    )?;
    expect(abc_file.is_file(), "the refused removal kept the record")?;
    expect(
        pid_of(ws, "abc")? == Some(abc_pid_before),
        "the refused removal did not stop or restart the program",
    )?;

    // stop → remove: the daemon deletes the generated file and drops the
    // programs in the same turn — no apply, no pending unregistration.
    let out = cli(bin, ws, &["stop", "abc/all"])?;
    expect(out.contains("abc"), "abc stopped before removal")?;
    let out = cli(bin, ws, &["remove", "abc/all"])?;
    expect(
        out.contains("generated config file removed") && out.contains("no apply needed"),
        &format!("remove reports the deleted file and no apply: {out:?}"),
    )?;
    expect(!abc_file.exists(), "apps/abc.toml is gone")?;
    expect(
        pid_of(ws, "abc")?.is_none(),
        "abc's program is gone from the projection",
    )?;

    let out = cli(bin, ws, &["stop", "fox/all"])?;
    expect(out.contains("fox"), "fox stopped before removal")?;
    let out = cli(bin, ws, &["remove", "fox/all"])?;
    expect(
        out.contains("generated config file removed"),
        "fox's generated file is deleted too",
    )?;
    expect(!apps.join("fox.toml").exists(), "apps/fox.toml is gone")?;

    // A link registration (gamma) is removed without touching the external
    // deployment file; the message names the kept body.
    let out = cli(bin, ws, &["stop", "gamma/all"])?;
    expect(out.contains("gamma"), "gamma stopped before removal")?;
    let out = cli(bin, ws, &["remove", "gamma/all"])?;
    expect(
        out.contains("deployment config kept at") && out.contains("no apply needed"),
        &format!("gamma's removal names the kept deployment config: {out:?}"),
    )?;
    expect(
        ws.root.join("app-gamma").join(DECLARATION_FILE).is_file(),
        "gamma's declaration file still exists",
    )?;
    expect(
        pid_of(ws, "gamma")?.is_none(),
        "gamma's program is gone from the projection",
    )?;

    // The success left no pending unregistration behind and needs no apply.
    let pending: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    let removed_pending = pending
        .get("apps_removed")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    expect(
        removed_pending.is_empty(),
        &format!("no pending注销 entry after remove: {pending}"),
    )?;
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    let apps: Vec<&str> = status
        .get("programs")
        .and_then(|p| p.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|p| p.get("app").and_then(|a| a.as_str()))
                .collect()
        })
        .unwrap_or_default();
    for gone in ["abc", "fox", "gamma"] {
        expect(
            !apps.contains(&gone),
            &format!("{gone} is absent from the status projection: {apps:?}"),
        )?;
    }
    Ok(())
}

// -- remove guard scenario group (guard-remove-until-stopped) ----------------

/// guard-remove-until-stopped acceptance, in its own workspace + daemon so the
/// main workspace's apps stay untouched for the later passes.
///
/// RG1: a live app refuses removal on `/v1` AND on `/api` (409, blocker list,
/// nothing changes). RG2: a hand-deleted *program* whose definition is gone but
/// whose process runs refuses the whole apply batch (the other in-scope change
/// is not applied, `--restart` does not exempt it, an out-of-scope apply and a
/// program-scoped apply still proceed), then a stop lets the apply remove it.
/// RG3: the same for a whole hand-deleted *app*. RG4: stop → `/api` remove is
/// one daemon action — external deployment body kept, no apply, no pending
/// unregistration, `/api/overview` no longer lists the app. RG5: a program in
/// `backoff` blocks removal as well; after a stop, `/v1` removal succeeds.
fn remove_guard_pass(bin: &Path) -> Result<()> {
    let ws = setup_workspace("guard")?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = remove_guard_scenarios(bin, &ws);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn remove_guard_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    let apps = ws.root.join("apps");
    let alpha_body = ws.root.join("app-alpha").join(DECLARATION_FILE);
    // spawn_daemon waits on the control endpoint; wait for the console too.
    let health = format!("http://127.0.0.1:{}/api/health", ws.webui_port);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !http_ok(&health) {
        if Instant::now() > deadline {
            bail!("the console never answered on {}", ws.webui_port);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    // registry::remove reports the canonicalized link target.
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let web_pid = wait_running(ws, "web")?;
    // Removal reports the blocker's state; wait past the startsecs judgement
    // so the conflict names `running` rather than the transient `starting`.
    wait_state(ws, "web", "running")?;
    wait_state(ws, "worker", "running")?;
    wait_state(ws, "job", "running")?;
    let pending_apps_removed = |ws: &Workspace| -> Result<Vec<String>> {
        let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
        Ok(v.get("apps_removed")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    };

    step("RG1. a live app is refused by /v1 and /api and nothing changes");
    let (code, body) = api_checked(ws, "POST", "/v1/apps/alpha/remove", "")?;
    expect(
        code == 409,
        &format!("/v1 removal of a live app is 409, got {code}: {body}"),
    )?;
    for needle in [
        "still has live program(s)",
        "web (running)",
        "worker (running)",
        "ak stop alpha",
    ] {
        expect(
            body.contains(needle),
            &format!("the /v1 conflict names {needle:?}: {body}"),
        )?;
    }
    let (code, body) = web_http(ws, "POST", "/api/apps/alpha/remove", None)?;
    expect(
        code == 409,
        &format!("/api removal of a live app is 409, got {code}: {body}"),
    )?;
    expect(
        body.contains("still has live program(s)") && body.contains("ak stop alpha"),
        &format!("the /api conflict carries the same message: {body}"),
    )?;
    let (ok, code, combined) = cli_try(bin, ws, &["remove", "alpha/all"])?;
    expect(
        !ok && code == 1,
        &format!("CLI removal of a live app exits 1, got {code}: {combined}"),
    )?;
    expect(
        combined.contains("still has live program(s)"),
        &format!("the CLI surfaces the daemon's conflict: {combined}"),
    )?;
    expect(
        apps.join("alpha.toml").is_file(),
        "the refused removal kept the record",
    )?;
    expect(
        pid_of(ws, "web")? == Some(web_pid) && pid_of(ws, "worker")?.is_some(),
        "the refused removal neither stopped nor restarted alpha's programs",
    )?;

    step("RG2. a hand-deleted running program refuses the whole apply batch");
    // Drop `worker` from alpha's definition and change `web` in the same edit.
    std::fs::write(
        &alpha_body,
        "[app]\nrestart = \"always\"\n\n[program.web]\ncommand = \"sleep 300000\"\nstartsecs = 0.2\n",
    )?;
    std::thread::sleep(Duration::from_secs(2)); // periodic detect window
    for restart in [false, true] {
        let args: Vec<&str> = if restart {
            vec!["apply", "--restart"]
        } else {
            vec!["apply"]
        };
        let (ok, code, combined) = cli_try(bin, ws, &args)?;
        expect(
            !ok && code == 1,
            &format!("apply {args:?} refuses the batch, got {code}: {combined}"),
        )?;
        expect(
            combined.contains("apply refused, nothing was stopped or restarted"),
            &format!("the refusal says nothing ran: {combined}"),
        )?;
        expect(
            combined.contains("alpha.worker (running)") && combined.contains("ak stop"),
            &format!("the refusal lists the blocker and the remedy: {combined}"),
        )?;
        expect(
            pid_of(ws, "web")? == Some(web_pid),
            "the in-scope web change was NOT applied by the refused batch",
        )?;
        expect(
            pid_of(ws, "worker")?.is_some(),
            "the deleted-but-running worker was not dropped",
        )?;
        expect(
            alpha_body.is_file(),
            "the on-disk edit is not undone by the refusal",
        )?;
    }
    let pending: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    let pending_programs: Vec<String> = pending
        .get("programs")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.get("program").and_then(|x| x.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for want in ["web", "worker"] {
        expect(
            pending_programs.iter().any(|p| p == want),
            &format!("{want} stays pending after the refusal: {pending}"),
        )?;
    }
    // Out of scope: an apply scoped to another app is not blocked.
    let out = cli(bin, ws, &["apply", "beta/all"])?;
    expect(
        out.contains("no changes"),
        &format!("beta-scoped apply proceeds: {out}"),
    )?;
    // Program scope: the surviving program's change applies on its own.
    let out = cli(bin, ws, &["apply", "alpha", "web"])?;
    expect(
        out.contains("update-and-restart"),
        &format!("the program-scoped apply is not blocked: {out}"),
    )?;
    let web_pid2 = wait_running(ws, "web")?;
    expect(web_pid2 != web_pid, "web restarted with the new definition")?;
    expect(
        pid_of(ws, "worker")?.is_some(),
        "worker survived the program-scoped apply (deletion out of scope)",
    )?;
    // Stop the program, then the apply performs the removal.
    let out = cli(bin, ws, &["stop", "alpha", "worker"])?;
    expect(out.contains("worker"), &format!("worker stopped: {out}"))?;
    let out = cli(bin, ws, &["apply"])?;
    expect(
        out.contains("removed:") && out.contains("alpha.worker"),
        &format!("apply removes the stopped program: {out}"),
    )?;
    expect(
        pid_of(ws, "worker")?.is_none(),
        "worker is gone from the projection",
    )?;

    step("RG3. a hand-deleted running app refuses the whole apply batch");
    let beta_pid = pid_of(ws, "job")?.expect("job running");
    std::fs::remove_file(apps.join("beta.toml"))?;
    std::thread::sleep(Duration::from_secs(2));
    let (ok, code, combined) = cli_try(bin, ws, &["apply", "--restart"])?;
    expect(
        !ok && code == 1,
        &format!("apply --restart refuses the deleted app, got {code}: {combined}"),
    )?;
    expect(
        combined.contains("beta.job (running)"),
        &format!("the refusal names the deleted app's live program: {combined}"),
    )?;
    expect(
        !apps.join("beta.toml").exists(),
        "the on-disk deletion is not rolled back",
    )?;
    expect(
        pid_of(ws, "job")? == Some(beta_pid),
        "--restart does not sneak the deletion through (job untouched)",
    )?;
    expect(
        pending_apps_removed(ws)?.contains(&"beta".to_string()),
        "the unregistration stays pending while it is refused",
    )?;
    let out = cli(bin, ws, &["stop", "beta", "job"])?;
    expect(out.contains("job"), &format!("job stopped: {out}"))?;
    let out = cli(bin, ws, &["apply"])?;
    expect(
        out.contains("app[beta] removed") && out.contains("removed:") && out.contains("beta.job"),
        &format!("apply performs the app removal after the stop: {out}"),
    )?;
    expect(
        pid_of(ws, "job")?.is_none(),
        "job is gone from the projection",
    )?;
    expect(
        pending_apps_removed(ws)?.is_empty(),
        "no pending unregistration left",
    )?;

    step("RG4. stop → /api remove is one daemon action (external body kept)");
    let out = cli(bin, ws, &["stop", "alpha/all"])?;
    expect(out.contains("web"), &format!("alpha stopped: {out}"))?;
    let (code, body) = web_http(ws, "POST", "/api/apps/alpha/remove", None)?;
    expect(
        code == 200,
        &format!("/api remove succeeds, got {code}: {body}"),
    )?;
    let v: serde_json::Value = serde_json::from_str(&body)?;
    expect(
        v["app"] == "alpha",
        &format!("the result names the app: {body}"),
    )?;
    expect(
        v["applied"] == true,
        &format!("the result reports an immediate daemon-side removal: {body}"),
    )?;
    expect(
        v["deleted_file"] == false,
        &format!("a link registration is not a generated file: {body}"),
    )?;
    expect(
        v["kept_config"] == canon(&alpha_body).display().to_string(),
        &format!("the kept deployment body path is reported: {body}"),
    )?;
    expect(
        v["result"]
            .as_str()
            .map(|r| r.contains("deployment config kept at") && r.contains("no apply needed"))
            .unwrap_or(false),
        &format!("the message says kept + no apply: {body}"),
    )?;
    expect(
        alpha_body.is_file(),
        "the external deployment config survives",
    )?;
    expect(
        !apps.join("alpha.toml").exists(),
        "the registration record is gone",
    )?;
    expect(
        pid_of(ws, "web")?.is_none(),
        "alpha's program left the projection",
    )?;
    let overview: serde_json::Value = serde_json::from_str(&web_get(ws, "/api/overview")?)?;
    let overview_apps: Vec<&str> = overview
        .get("programs")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.get("app").and_then(|x| x.as_str()))
                .collect()
        })
        .unwrap_or_default();
    expect(
        !overview_apps.contains(&"alpha"),
        &format!("the console projection dropped alpha too: {overview_apps:?}"),
    )?;
    expect(
        pending_apps_removed(ws)?.is_empty(),
        "the removal left no pending unregistration",
    )?;

    step("RG5. a program in backoff blocks removal; stop then /v1 remove works");
    let flaky = ws.root.join("app-flaky");
    std::fs::create_dir_all(&flaky)?;
    let flaky_body = flaky.join(DECLARATION_FILE);
    std::fs::write(
        &flaky_body,
        "[app]\nrestart = \"always\"\n\n[program.slow]\ncommand = \"sleep 0.5\"\nstartsecs = 0.2\nrestart_backoff = 30\nmax_restart_backoff = 30\n",
    )?;
    link_registration(&flaky_body, &apps.join("flaky.toml"))?;
    std::thread::sleep(Duration::from_secs(2)); // periodic detect window
    let out = cli(bin, ws, &["apply", "flaky/all"])?;
    expect(out.contains("flaky.slow"), &format!("flaky applied: {out}"))?;
    wait_state(ws, "slow", "backoff")?;
    let (ok, code, combined) = cli_try(bin, ws, &["remove", "flaky/all"])?;
    expect(
        !ok && code == 1,
        &format!("removal with a backoff program exits 1, got {code}: {combined}"),
    )?;
    expect(
        combined.contains("slow (backoff)"),
        &format!("backoff is not exempt from the guard: {combined}"),
    )?;
    expect(
        apps.join("flaky.toml").is_file(),
        "the refused removal keeps the record",
    )?;
    let out = cli(bin, ws, &["stop", "flaky/all"])?;
    expect(out.contains("slow"), &format!("flaky stopped: {out}"))?;
    let (code, body) = api_checked(ws, "POST", "/v1/apps/flaky/remove", "")?;
    expect(
        code == 200,
        &format!("/v1 remove succeeds after the stop, got {code}: {body}"),
    )?;
    let v: serde_json::Value = serde_json::from_str(&body)?;
    expect(
        v["kept_config"] == canon(&flaky_body).display().to_string(),
        &format!("the link target is reported as kept: {body}"),
    )?;
    expect(!apps.join("flaky.toml").exists(), "flaky's record is gone")?;
    expect(pid_of(ws, "slow")?.is_none(), "flaky's program is gone")?;

    step("RG6. shell `remove` is the same daemon action (conflict → stop → one-step)");
    // A fresh app so the shell contract is exercised on its own target.
    let shellapp = ws.root.join("app-shellrm");
    std::fs::create_dir_all(&shellapp)?;
    let shellapp_body = shellapp.join(DECLARATION_FILE);
    std::fs::write(
        &shellapp_body,
        "[app]\nrestart = \"always\"\n\n[program.svc2]\ncommand = \"sleep 300000\"\nstartsecs = 0.2\n",
    )?;
    link_registration(&shellapp_body, &apps.join("shellrm.toml"))?;
    std::thread::sleep(Duration::from_secs(2)); // periodic detect window
    let out = cli(bin, ws, &["apply", "shellrm/all"])?;
    expect(
        out.contains("shellrm.svc2"),
        &format!("shellrm applied: {out}"),
    )?;
    wait_state(ws, "svc2", "running")?;
    // `shell -e` maps the control-plane 409 to exit 1 and prints the daemon's
    // blocker list (shell-client: 拒绝时显示阻塞程序与先 stop 的提示).
    let (ok, code, combined) = cli_try(bin, ws, &["shell", "-e", "remove shellrm/all"])?;
    expect(
        !ok && code == 1,
        &format!("shell remove of a live app exits 1, got {code}: {combined}"),
    )?;
    expect(
        combined.contains("svc2 (running)") && combined.contains("stop shellrm"),
        &format!("the shell shows the blockers and the remedy: {combined}"),
    )?;
    expect(
        apps.join("shellrm.toml").is_file(),
        "the refused shell removal kept the record",
    )?;
    expect(
        pid_of(ws, "svc2")?.is_some(),
        "the refused shell removal did not stop the program",
    )?;
    // stop → remove in one shell command: no apply, record and projection gone.
    let out = cli(bin, ws, &["shell", "-e", "stop shellrm/all"])?;
    expect(out.contains("svc2"), &format!("shell stop reported: {out}"))?;
    let out = cli(bin, ws, &["shell", "-e", "remove shellrm/all"])?;
    expect(
        out.contains("deployment config kept at") && out.contains("no apply needed"),
        &format!("shell remove reports kept config and no apply: {out}"),
    )?;
    expect(!apps.join("shellrm.toml").exists(), "the record is gone")?;
    expect(
        pid_of(ws, "svc2")?.is_none(),
        "the program left the projection",
    )?;
    expect(
        pending_apps_removed(ws)?.is_empty(),
        "the shell removal left no pending unregistration",
    )?;

    step("RG7. /api/apply refuses the live deletion with the /v1 409 semantics");
    let batchy = ws.root.join("app-batchy");
    std::fs::create_dir_all(&batchy)?;
    let batchy_body = batchy.join(DECLARATION_FILE);
    std::fs::write(
        &batchy_body,
        "[app]\nrestart = \"always\"\n\n[program.b2]\ncommand = \"sleep 300000\"\nstartsecs = 0.2\n",
    )?;
    link_registration(&batchy_body, &apps.join("batchy.toml"))?;
    std::thread::sleep(Duration::from_secs(2)); // periodic detect window
    let out = cli(bin, ws, &["apply", "batchy/all"])?;
    expect(out.contains("batchy.b2"), &format!("batchy applied: {out}"))?;
    wait_state(ws, "b2", "running")?;
    let pid = pid_of(ws, "b2")?.expect("b2 running before the refusal");
    std::fs::remove_file(apps.join("batchy.toml"))?;
    std::thread::sleep(Duration::from_secs(2)); // periodic detect window
    let (v1_code, v1_body) = api_checked(ws, "POST", "/v1/apply", "{}")?;
    let (web_code, web_body) = web_http(ws, "POST", "/api/apply", Some("{}"))?;
    expect(
        v1_code == 409 && web_code == 409,
        &format!(
            "/v1 and /api both refuse with 409, got {v1_code}/{web_code}: {v1_body} {web_body}"
        ),
    )?;
    for needle in [
        "apply refused, nothing was stopped or restarted",
        "batchy.b2 (running)",
        "ak stop",
    ] {
        expect(
            v1_body.contains(needle),
            &format!("the /v1 409 names {needle:?}: {v1_body}"),
        )?;
    }
    expect(
        web_body.contains("batchy.b2 (running)"),
        &format!("the /api 409 carries the same blocker list: {web_body}"),
    )?;
    expect(
        !apps.join("batchy.toml").exists(),
        "the on-disk deletion is not rolled back",
    )?;
    expect(
        pid_of(ws, "b2")? == Some(pid),
        "the refused /api apply did not stop or restart b2",
    )?;
    expect(
        pending_apps_removed(ws)?.contains(&"batchy".to_string()),
        "the unregistration stays pending after the refused /api apply",
    )?;
    // Cleaning up: stop then let apply finish the removal.
    let out = cli(bin, ws, &["stop", "batchy/all"])?;
    expect(out.contains("b2"), &format!("b2 stopped: {out}"))?;
    let out = cli(bin, ws, &["apply"])?;
    expect(
        out.contains("app[batchy] removed"),
        &format!("apply performs the pending removal: {out}"),
    )?;
    Ok(())
}

// -- cli-revamp scenario group -------------------------------------------------

/// cli-revamp acceptance: the unified `run` verb (start / ad-hoc), `log`
/// multi-program aggregation, `ps` table vs `--out json`, the four `restart`
/// policies with the persisted user-stop record, and the legacy-alias rules.
/// Self-contained: it runs in its own workspace with its own daemon (restarting
/// it mid-pass is part of the restart-policy scenarios).
fn revamp_pass(bin: &Path) -> Result<()> {
    let ws = setup_workspace("revamp")?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = revamp_scenarios(bin, &ws, &mut daemon);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

/// The scenarios run against `daemon`, which they may restart in place (the
/// live handle is kept in `daemon` so `revamp_pass` always shuts it down).
fn revamp_scenarios(bin: &Path, ws: &Workspace, daemon: &mut Daemon) -> Result<()> {
    step("R1. `start <app>` starts a stopped program; `--app` is gone");
    // The old commentary: `start` used to be removed. It is the start verb
    // again (refine-cli-verbs): the bare app name fans out over the app and
    // the second positional narrows to one program.
    cli(bin, ws, &["stop", "alpha", "web"])?;
    wait_state_in(ws, "web", &["stopped"])?;
    let out = cli(bin, ws, &["start", "alpha", "web"])?;
    expect(
        out.contains("web"),
        &format!("start <app> <program> reports the program: {out:?}"),
    )?;
    wait_running(ws, "web")?;
    // The removed fan-out flag is rejected before clap (exit 2), for all
    // three verbs; `--name` belongs to `run` and is unknown here.
    for verb in ["start", "stop", "restart"] {
        let (ok, code, combined) = cli_try(bin, ws, &[verb, "--app", "alpha"])?;
        expect(
            !ok && code == 2,
            &format!("`{verb} --app alpha` is rejected with exit 2, got {code}: {combined:?}"),
        )?;
    }

    step("R2. `<app>/all` fans out over the app; the second arg narrows one program");
    // alpha has two programs (web, worker): `<app>/all` starts both.
    let out = cli(bin, ws, &["start", "alpha/all"])?;
    expect(
        out.contains("web") && out.contains("worker"),
        &format!("start <app>/all fans out over both programs: {out:?}"),
    )?;
    wait_running(ws, "web")?;
    wait_running(ws, "worker")?;
    // The second positional narrows to one program and reports the three
    // fields `{program, config, pid}`.
    cli(bin, ws, &["stop", "alpha", "worker"])?;
    wait_state_in(ws, "worker", &["stopped"])?;
    let out = cli(bin, ws, &["start", "alpha", "worker"])?;
    expect(
        out.contains("worker") && out.contains("pid=") && out.contains("started"),
        &format!("start <app> <program> reports the single program: {out:?}"),
    )?;
    wait_running(ws, "worker")?;
    // An unknown program is a 404 → exit 1, with the ad-hoc registration hint.
    let (ok, code, combined) = cli_try(bin, ws, &["start", "alpha", "nosuch"])?;
    expect(
        !ok && code == 1,
        &format!("unknown program exits 1, got {code}"),
    )?;
    expect(
        combined.contains("404") || combined.contains("unknown program"),
        "the error carries the 404/unknown-program message",
    )?;
    expect(
        combined.contains("run -- <cmd...>"),
        "the 404 points at the ad-hoc `run --` registration form",
    )?;
    // A program of another app is a scope error, not a silent retarget.
    let (ok, code, combined) = cli_try(bin, ws, &["start", "beta", "web"])?;
    expect(
        !ok && code == 1,
        &format!("a cross-app program is a scope error (exit 1), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("does not belong to app"),
        &format!("the error explains the scope mismatch: {combined:?}"),
    )?;
    // Starting an already-running program is the control-plane 409 → exit 1.
    let (ok, code, combined) = cli_try(bin, ws, &["start", "alpha", "web"])?;
    expect(
        !ok && code == 1,
        &format!("starting a running program is a 409 (exit 1), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("409") || combined.contains("already running"),
        &format!("the error carries the 409/already-running message: {combined:?}"),
    )?;

    step("R3. run ad-hoc cold registration + `--cmd`/`--` equivalence + default refusal");
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let out = cli(
        bin,
        ws,
        &["run", "--", &sleep_s, "123", "--name", "adhoc-a"],
    )?;
    expect(
        out.contains("started") && out.contains("config:") && out.contains("pid:"),
        &format!("run -- registers and reports {{program, config, pid}}: {out:?}"),
    )?;
    expect(
        out.contains("adhoc-a"),
        &format!("the report names the new program: {out:?}"),
    )?;
    let a_cfg = ws.root.join("apps/adhoc/adhoc-a.toml");
    expect(a_cfg.is_file(), "adhoc-a.toml generated")?;
    let a_text = std::fs::read_to_string(&a_cfg)?;
    expect(
        a_text.contains("command") && a_text.contains("args"),
        "the generated config names the command and args",
    )?;
    // `--cmd` produces an identical command/args/name.
    let out = cli(
        bin,
        ws,
        &[
            "run",
            "--cmd",
            &format!("{sleep_s} 123"),
            "--name",
            "adhoc-b",
        ],
    )?;
    expect(
        out.contains("started"),
        &format!("--cmd registers too: {out:?}"),
    )?;
    let b_text = std::fs::read_to_string(ws.root.join("apps/adhoc/adhoc-b.toml"))?;
    expect(
        a_text.replace("adhoc-a", "adhoc-X") == b_text.replace("adhoc-b", "adhoc-X"),
        "`--` and `--cmd` produce the same registration modulo the name",
    )?;
    // Refuse-run-existing-app 4.1/4.3: a same-name re-submission WITHOUT
    // `--force` is refused with zero side effects — the record bytes and mtime
    // stay put, the running PID is neither stopped nor replaced, and the error
    // names the app plus the `--force` escape. There is no implicit
    // regeneration anymore (app-registry: 同名 ad-hoc 提交默认拒绝).
    step("R3b. a same-name re-submission is refused by default (no --force)");
    let pid_before = pid_of(ws, "adhoc-a")?.expect("adhoc-a is running");
    let a_text_before = std::fs::read_to_string(&a_cfg)?;
    let a_mtime_before = std::fs::metadata(&a_cfg)?.modified()?;
    let files_before = app_dir_files(ws);
    let changed_cmd = format!("{sleep_s} 456");
    let attempts: Vec<(&str, Vec<&str>)> = vec![
        (
            "changed args",
            vec!["run", "--", &sleep_s, "456", "--name", "adhoc-a"],
        ),
        (
            "identical args",
            vec!["run", "--", &sleep_s, "123", "--name", "adhoc-a"],
        ),
        (
            "--restart=no",
            vec![
                "run",
                "--",
                &sleep_s,
                "456",
                "--name",
                "adhoc-a",
                "--restart=no",
            ],
        ),
        (
            "--cmd form",
            vec!["run", "--cmd", &changed_cmd, "--name", "adhoc-a"],
        ),
    ];
    for (label, args) in attempts {
        let (ok, code, combined) = cli_try(bin, ws, &args)?;
        expect(
            !ok && code != 0,
            &format!("a same-name re-run ({label}) is refused, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("adhoc-a"),
            &format!("the refusal ({label}) names the app: {combined:?}"),
        )?;
        expect(
            combined.contains("--force"),
            &format!("the refusal ({label}) points at --force: {combined:?}"),
        )?;
        expect(
            std::fs::read_to_string(&a_cfg)? == a_text_before,
            &format!("the refusal ({label}) left the record bytes unchanged"),
        )?;
        expect(
            std::fs::metadata(&a_cfg)?.modified()? == a_mtime_before,
            &format!("the refusal ({label}) left the record mtime unchanged"),
        )?;
        expect(
            pid_of(ws, "adhoc-a")? == Some(pid_before),
            &format!("the refusal ({label}) did not restart the process"),
        )?;
        if cfg!(unix) {
            expect(
                pid_alive(pid_before),
                &format!("the existing process ({pid_before}) is still alive after {label}"),
            )?;
        }
        expect(
            !ws.root.join("apps/adhoc/adhoc-a.toml.pending").exists(),
            &format!("the refusal ({label}) left no placeholder"),
        )?;
        expect(
            app_dir_files(ws) == files_before,
            &format!(
                "the refusal ({label}) left app_dir untouched: {:?}",
                app_dir_files(ws)
            ),
        )?;
    }
    // Command resolution failure exits 2 with no artifact.
    let (ok, code, combined) =
        cli_try(bin, ws, &["run", "--", "definitely-not-a-real-cmd", "--x"])?;
    expect(
        !ok && code == 2,
        &format!("an unresolvable command exits 2, got {code}: {combined}"),
    )?;
    expect(
        !ws.root.join("apps/definitely-not-a-real-cmd.toml").exists(),
        "a failed resolution leaves no registration",
    )?;
    // `--restart=no` registers without pulling up.
    cli(
        bin,
        ws,
        &[
            "run",
            "--",
            &sleep_s,
            "789",
            "--name",
            "adhoc-quiet",
            "--restart=no",
        ],
    )?;
    let quiet = std::fs::read_to_string(ws.root.join("apps/adhoc/adhoc-quiet.toml"))?;
    expect(
        quiet.contains("restart = \"no\""),
        "the restart literal is written straight into the config",
    )?;
    expect(
        pid_of(ws, "adhoc-quiet")?.is_none(),
        "--restart=no registers but does not start",
    )?;
    // Refuse-run-existing-app 4.2: a registered-but-NOT-running app is refused
    // too — the record is not rewritten and no process is created.
    let quiet_cfg = ws.root.join("apps/adhoc/adhoc-quiet.toml");
    let quiet_before = std::fs::read_to_string(&quiet_cfg)?;
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--", &sleep_s, "789", "--name", "adhoc-quiet"],
    )?;
    expect(
        !ok && code != 0,
        &format!("re-running a stopped registration is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("adhoc-quiet") && combined.contains("--force"),
        &format!("the refusal names the app and --force: {combined:?}"),
    )?;
    expect(
        std::fs::read_to_string(&quiet_cfg)? == quiet_before,
        "the stopped registration's record is unchanged",
    )?;
    expect(
        pid_of(ws, "adhoc-quiet")?.is_none(),
        "the refused re-run started no process",
    )?;
    expect(
        !ws.root.join("apps/adhoc/adhoc-quiet.toml.pending").exists(),
        "the refused re-run left no placeholder",
    )?;
    // Reserved `all` is refused.
    let (ok, _code, combined) = cli_try(bin, ws, &["run", "--", &sleep_s, "--name", "all"])?;
    expect(!ok, "run --name all is rejected")?;
    expect(
        combined.contains("reserved"),
        "the reserved-word error explains",
    )?;

    step("R4. restart = no stays down; always pull-up after a daemon restart");
    // adhoc-quiet (restart = no) stays stopped across a daemon restart, while
    // a user-stopped `always` program is pulled back up.
    cli(bin, ws, &["stop", "beta", "job"])?;
    wait_state_in(ws, "job", &["stopped"])?;
    shutdown_and_wait(bin, ws)?;
    *daemon = spawn_daemon(bin, ws)?;
    wait_running(ws, "job")?;
    expect(
        pid_of(ws, "adhoc-quiet")?.is_none(),
        "restart = no stays stopped across the daemon restart",
    )?;

    step("R5. unless-stopped honors the persisted user-stop record across restart");
    cli(
        bin,
        ws,
        &[
            "run",
            "--cmd",
            &format!("{sleep_s} 999"),
            "--name",
            "adhoc-us",
            "--restart=unless-stopped",
        ],
    )?;
    wait_running(ws, "adhoc-us")?;
    cli(bin, ws, &["stop", "adhoc-us"])?;
    // harden-daemon-autostart: the record lives in the effective state_dir
    // (this workspace pins one) — never in log_dir.
    let state_file = ws.root.join("state/state.json");
    let state_text = std::fs::read_to_string(&state_file).unwrap_or_default();
    expect(
        state_text.contains("adhoc-us"),
        &format!("the user-stop record was persisted: {state_text:?}"),
    )?;
    shutdown_and_wait(bin, ws)?;
    // A plain shutdown must NOT add a record for a program it stops: `job`
    // (restart = always) is pulled back up, proving shutdown wrote nothing.
    *daemon = spawn_daemon(bin, ws)?;
    expect(
        pid_of(ws, "adhoc-us")?.is_none(),
        "unless-stopped stays stopped after the daemon restart (record kept)",
    )?;
    wait_running(ws, "job")?;
    // An explicit start clears the record.
    cli(bin, ws, &["start", "adhoc-us"])?;
    wait_running(ws, "adhoc-us")?;
    let state_text = std::fs::read_to_string(&state_file).unwrap_or_default();
    expect(
        !state_text.contains("adhoc-us"),
        &format!("an explicit start cleared the record: {state_text:?}"),
    )?;

    step("R6. legacy field aliases read; same-layer mixing is rejected");
    let alias_dir = ws.root.join("alias-app");
    std::fs::create_dir_all(&alias_dir)?;
    let alias_file = alias_dir.join(DECLARATION_FILE);
    std::fs::write(
        &alias_file,
        "[app]\nautostart = true\nautorestart = \"on-failure\"\n[program.p]\ncommand = 'sleep 100'\n",
    )?;
    let out = cli(bin, ws, &["validate", &alias_file.to_string_lossy()])?;
    expect(out.contains("OK"), "legacy aliases still validate: {out}")?;
    std::fs::write(
        &alias_file,
        "[program.p]\ncommand = 'sleep 100'\nrestart = 'always'\nautorestart = 'on-failure'\n",
    )?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &alias_file.to_string_lossy()])?;
    expect(
        !ok,
        "mixing restart and autorestart in one layer is rejected",
    )?;
    expect(
        combined.contains("mixed") || combined.contains("cannot be mixed"),
        &format!("the error explains the mixing: {combined:?}"),
    )?;

    step("R7. ps table by default; --out json keeps the projection");
    let table = cli(bin, ws, &["ps"])?;
    expect(
        ["NAME", "APP", "STATE", "PID", "RESTARTS", "UNHEALTHY"]
            .iter()
            .all(|h| table.contains(h)),
        &format!("ps default prints the table header: {table:?}"),
    )?;
    // control-plane spec: the table adds the registry information — the
    // config-object path (per program) and the app description — plus the
    // shared PENDING column (refine-cli-verbs).
    expect(
        table.contains("CONFIG") && table.contains("DESCRIPTION") && table.contains("PENDING"),
        &format!("ps adds the CONFIG / DESCRIPTION / PENDING columns: {table:?}"),
    )?;
    expect(
        table.contains(
            &ws.root
                .join("app-alpha")
                .join(DECLARATION_FILE)
                .display()
                .to_string(),
        ) || table.contains(
            &ws.root
                .join("app-beta")
                .join(DECLARATION_FILE)
                .display()
                .to_string(),
        ),
        &format!("the CONFIG column carries the config-body path: {table:?}"),
    )?;
    expect(
        table.contains("beta app"),
        &format!("the DESCRIPTION column carries the app description: {table:?}"),
    )?;
    expect(
        !table.contains('{') && !table.contains('}'),
        "the default output is not JSON",
    )?;
    let json = cli(bin, ws, &["ps", "--out", "json"])?;
    expect(
        json.trim_start().starts_with('{'),
        "ps --out json is pretty JSON",
    )?;
    expect(
        json.contains("\"programs\"") && json.contains("\"daemon\""),
        "the JSON carries the daemon + programs projection",
    )?;
    // control-plane spec: `ps --out json` equals GET /v1/status. Only the
    // volatile clock fields are normalized away; everything else must match.
    let mut cli_v: serde_json::Value = serde_json::from_str(&json)?;
    let mut api_v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    normalize_volatile(&mut cli_v);
    normalize_volatile(&mut api_v);
    expect(
        cli_v == api_v,
        &format!("`ps --out json` equals GET /v1/status: cli={cli_v} api={api_v}"),
    )?;

    step("R8. log multi-program aggregation: prefixes, both streams, 404 exit 1");
    if cfg!(unix) {
        // Two programs that actually emit output (the `sleep` apps above are
        // silent). `sh` is unix-only.
        let echo_dir = ws.root.join("echo-app");
        std::fs::create_dir_all(&echo_dir)?;
        let echo_file = echo_dir.join(DECLARATION_FILE);
        std::fs::write(
            &echo_file,
            "[app]\nrestart = \"always\"\n\n[program.echo-a]\ncommand = 'sh'\nargs = ['-c', 'while true; do echo a-line; sleep 0.2; done']\nstartsecs = 0.2\n\n[program.echo-b]\ncommand = 'sh'\nargs = ['-c', 'while true; do echo b-line; sleep 0.2; done']\nstartsecs = 0.2\n",
        )?;
        cli(
            bin,
            ws,
            &["compose", echo_file.to_str().unwrap(), "--name", "echo"],
        )?;
        cli(bin, ws, &["apply", "echo/all"])?;
        wait_running(ws, "echo-a")?;
        wait_running(ws, "echo-b")?;
        // Give the ring buffer a moment to accumulate a line.
        std::thread::sleep(Duration::from_millis(600));
        let multi = cli(bin, ws, &["log", "echo-a", "echo-b", "--tail", "1"])?;
        expect(
            multi.contains("[echo-a]") && multi.contains("[echo-b]"),
            &format!("multi-program log prefixes each line: {multi:?}"),
        )?;
        let single = cli(bin, ws, &["log", "echo-a", "--tail", "1"])?;
        expect(
            !single.contains("[echo-a]"),
            &format!("single-program log adds no prefix: {single:?}"),
        )?;
        // `--stream both` is accepted (both streams visible).
        let _ = cli(
            bin,
            ws,
            &["log", "echo-a", "--stream", "both", "--tail", "1"],
        )?;
    } else {
        println!("    (windows: the multi-program log scenario needs sh; skipping)");
    }
    let (ok, code, _combined) = cli_try(bin, ws, &["log", "ghost", "--tail", "1"])?;
    expect(
        !ok && code == 1,
        &format!("logging an unknown program exits 1, got {code}"),
    )?;

    let _ = &mut *daemon;
    Ok(())
}

// -- run-daemon-first scenario group ------------------------------------------

/// run-daemon-first acceptance (tasks.md §8): its own workspace with an EMPTY
/// `app_dir` so every residue assertion ("no `.toml`, no `.toml.pending`") is
/// exact. The offline half runs before the daemon exists; the rest drives a
/// daemon that this pass owns.
fn run_daemon_first_pass(bin: &Path) -> Result<()> {
    let ws = setup_runfirst_workspace()?;
    let result = runfirst_scenarios(bin, &ws);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

/// A minimal isolated workspace: empty `apps/`, its own control + webui ports.
/// No `[app-default]` section, so the built-in `startsecs` default (3.0) is
/// exactly what the ad-hoc startup window uses.
fn setup_runfirst_workspace() -> Result<Workspace> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-runfirst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs", "fan-app", "slow-app", "mixed-app"] {
        std::fs::create_dir_all(root.join(d)).context("create runfirst dirs")?;
    }
    let control_socket = control_socket_in(&root);
    let webui_port = free_port()?;
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    // Explicit workspace-local state_dir — same isolation rule as setup_workspace
    // (harden-daemon-autostart): the derived default is shared per-user.
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.5\napp_dir = \"apps\"\n\n[webui]\nlisten = \"127.0.0.1:{webui_port}\"\n",
            socket = socket_toml_value(&control_socket),
        ),
    )?;
    Ok(Workspace {
        root,
        control_socket,
        webui_port,
    })
}

/// The app_dir entries (sorted; `adhoc/` contents recursed with an
/// `adhoc/` prefix) — the raw material for residue assertions.
fn app_dir_files(ws: &Workspace) -> Vec<String> {
    let dir = ws.root.join("apps");
    let mut out: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    // The run-product area (add-compose-up D1) is part of the registry view.
    let adhoc = dir.join("adhoc");
    if adhoc.is_dir() {
        for f in std::fs::read_dir(&adhoc)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
        {
            out.push(format!(
                "adhoc/{}",
                f.file_name().to_string_lossy().into_owned()
            ));
        }
    }
    out.sort();
    out
}

/// Assert no residue for `name` in BOTH registry areas: neither the record nor
/// its placeholder at the top level or in `adhoc/`, and no stray
/// `.toml.pending` anywhere (app-registry spec: 失败不留残留).
fn expect_no_residue(ws: &Workspace, name: &str) -> Result<()> {
    let dir = ws.root.join("apps");
    for area in ["", "adhoc/"] {
        expect(
            !dir.join(format!("{area}{name}.toml")).exists(),
            &format!("no {area}{name}.toml residue"),
        )?;
        expect(
            !dir.join(format!("{area}{name}.toml.pending")).exists(),
            &format!("no {area}{name}.toml.pending residue"),
        )?;
    }
    let stray: Vec<String> = app_dir_files(ws)
        .into_iter()
        .filter(|f| f.ends_with(".toml.pending"))
        .collect();
    expect(
        stray.is_empty(),
        &format!("no placeholder residue at all: {stray:?}"),
    )
}

/// POST a JSON body to a control-plane path and return `(status, raw body)`.
/// `-N` disables curl buffering so a chunked NDJSON stream arrives as-is.
fn post_ndjson(ws: &Workspace, path: &str, body: &serde_json::Value) -> Result<(u16, String)> {
    post_ndjson_at(&ws.control_socket, path, body)
}

/// [`post_ndjson`] against an explicit endpoint (secondary workspaces).
fn post_ndjson_at(endpoint: &Path, path: &str, body: &serde_json::Value) -> Result<(u16, String)> {
    control_http(endpoint, "POST", path, Some(&body.to_string()))
}

/// Spawn the daemon against an explicit config, waiting for control-socket
/// health. The endpoint the config pins is passed separately for polling.
fn spawn_daemon_at(bin: &Path, cfg: &Path, endpoint: &Path) -> Result<Daemon> {
    let out = std::fs::File::create(cfg.with_extension("out.log"))?;
    let err = out.try_clone()?;
    let mut child = Command::new(bin)
        .arg("--config")
        .arg(cfg)
        .args(["daemon", "start", "--foreground"])
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .context("spawn secondary daemon")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if Instant::now() > deadline {
            let _ = child.kill();
            bail!("secondary daemon did not become healthy in 20s");
        }
        if let Ok(Some(_)) = child.try_wait() {
            let log = std::fs::read_to_string(cfg.with_extension("out.log")).unwrap_or_default();
            bail!("secondary daemon exited during startup: {}", log.trim());
        }
        if socket_health_ok(endpoint) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(Daemon { child })
}

/// pid of a program on an explicit control endpoint.
fn pid_of_at(endpoint: &Path, program: &str) -> Result<Option<u32>> {
    let (code, body) = socket_get(endpoint, &format!("/v1/programs/{program}"))?;
    if code == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&code) {
        bail!("GET {program} -> {code}: {body}");
    }
    let v: serde_json::Value = serde_json::from_str(&body)?;
    Ok(v.get("pid").and_then(|p| p.as_u64()).map(|p| p as u32))
}

/// Shut down a daemon on an explicit control endpoint and reap it.
fn shutdown_daemon_at(endpoint: &Path, daemon: &mut Daemon) {
    let _ = control_http(endpoint, "POST", "/v1/shutdown", None);
    for _ in 0..60 {
        if matches!(daemon.child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = daemon.child.kill();
    let _ = daemon.child.wait();
}

/// Parse the terminal (last non-empty) NDJSON frame of a streamed body.
fn last_ndjson_frame(body: &str) -> Option<serde_json::Value> {
    body.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .next_back()
}

/// Run the daemon-first scenarios: the offline half (8.4) first, then a daemon
/// this pass spawns and shuts down itself.
fn runfirst_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    runfirst_offline(bin, ws)?;
    let mut daemon = spawn_daemon(bin, ws)?;
    let result = runfirst_online(bin, ws, &mut daemon);
    shutdown_daemon(ws, &mut daemon);
    result
}

/// 8.4: with the daemon down, every `run` form exits 3, derives no daemon and
/// leaves `app_dir` untouched (background-daemon / control-plane spec).
fn runfirst_offline(bin: &Path, ws: &Workspace) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let before = app_dir_files(ws);

    step("RDF0. offline `run` forms exit 3 and derive no daemon (background-daemon)");
    expect(
        !socket_health_ok(&ws.control_socket),
        "the runfirst workspace starts with no daemon",
    )?;
    let cmd_form = format!("{sleep_s} 1");
    let forms: [&[&str]; 4] = [
        &["start", "web"],
        &["run", "--", &sleep_s, "--name", "cold"],
        &["run", "--cmd", &cmd_form, "--name", "cold2"],
        &["start", "ghost"],
    ];
    for args in forms {
        let (ok, code, combined) = cli_try(bin, ws, args)?;
        expect(
            !ok && code == 3,
            &format!("offline {args:?} exits 3, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("unreachable"),
            &format!("{args:?} reports the daemon unreachable"),
        )?;
    }
    expect(
        !socket_health_ok(&ws.control_socket),
        "no daemon was derived in the background",
    )?;
    expect(
        app_dir_files(ws) == before,
        &format!("app_dir is unchanged: {:?}", app_dir_files(ws)),
    )?;
    Ok(())
}

/// The online half of the daemon-first acceptance (§8.1–8.3, §8.5–8.6).
fn runfirst_online(bin: &Path, ws: &Workspace, daemon: &mut Daemon) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let apps = ws.root.join("apps");

    // -- 8.1: start <app> / ad-hoc run -- / --json / blocking ----------------

    step("RDF1. ad-hoc `run --` registers and returns {program, config, pid}");
    let out = cli(bin, ws, &["run", "--", &sleep_s, "300", "--name", "web"])?;
    expect(
        out.contains("web") && out.contains(&apps_web_seg()) && out.contains("pid:"),
        &format!("run -- reports program/config/pid: {out:?}"),
    )?;
    expect(
        apps.join("adhoc/web.toml").is_file(),
        "the registration landed in app_dir",
    )?;
    let web_pid = wait_running(ws, "web")?;
    expect(
        out.contains(&web_pid.to_string()),
        &format!("the reported pid is the live one ({web_pid})"),
    )?;

    step("RDF2. `start <program>` returns name/config/pid for a stopped standalone");
    cli(bin, ws, &["stop", "web"])?;
    wait_state_in(ws, "web", &["stopped"])?;
    let out = cli(bin, ws, &["start", "web"])?;
    expect(
        out.contains("web") && out.contains(&apps_web_seg()) && out.contains("pid="),
        &format!("start <app> renders the three fields: {out:?}"),
    )?;
    let web2 = wait_running(ws, "web")?;
    expect(
        out.contains(&web2.to_string()),
        &format!("the pid in the output is the live one ({web2})"),
    )?;

    step("RDF3. `start <program> --json` is a machine-readable single object");
    cli(bin, ws, &["stop", "web"])?;
    wait_state_in(ws, "web", &["stopped"])?;
    let out = cli(bin, ws, &["start", "web", "--json"])?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).context("run --json parses")?;
    expect(
        v.get("name").and_then(|n| n.as_str()) == Some("web"),
        &format!("json carries name: {out:?}"),
    )?;
    expect(
        v.get("config_path")
            .and_then(|c| c.as_str())
            .map(|c| c.ends_with("web.toml"))
            .unwrap_or(false),
        &format!("json carries config_path: {out:?}"),
    )?;
    expect(
        v.get("pid").and_then(|p| p.as_u64()).is_some(),
        &format!("json carries a numeric pid: {out:?}"),
    )?;
    expect(
        v.get("status").and_then(|s| s.as_str()) == Some("started"),
        &format!("json carries status: {out:?}"),
    )?;

    step("RDF4. ad-hoc `run --json -- <cmd>` is the same single object");
    let out = cli(
        bin,
        ws,
        &["run", "--json", "--", &sleep_s, "301", "--name", "json-web"],
    )?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).context("adhoc --json parses")?;
    expect(
        v.get("name").and_then(|n| n.as_str()) == Some("json-web")
            && v.get("pid").and_then(|p| p.as_u64()).is_some(),
        &format!("adhoc --json is a single object with name/pid: {out:?}"),
    )?;

    step("RDF5. `start <app>/all` fans out one line per program; `--json` is an array");
    std::fs::write(
        ws.root.join("fan-app").join(DECLARATION_FILE),
        format!(
            "[app]\nrestart = \"always\"\n\n[program.fa]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n\n[program.fb]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n"
        ),
    )?;
    cli(
        bin,
        ws,
        &[
            "compose",
            ws.root.join("fan-app").to_str().unwrap(),
            "--name",
            "fan",
        ],
    )?;
    cli(bin, ws, &["apply", "fan/all"])?;
    wait_running(ws, "fa")?;
    wait_running(ws, "fb")?;
    let out = cli(bin, ws, &["start", "fan/all"])?;
    let (pa, pb) = (out.find("fa "), out.find("fb "));
    expect(
        matches!((pa, pb), (Some(a), Some(b)) if a < b),
        &format!("fan-out lists fa then fb, one line each: {out:?}"),
    )?;
    expect(
        out.contains("config=") && out.contains("pid="),
        &format!("each fan-out line carries config and pid: {out:?}"),
    )?;
    expect(
        // The config_path names the registered deployment file: with a
        // symlink registration that resolves to the source body
        // (appkeeper.toml); the hard-link fallback (unprivileged Windows)
        // reports the link itself (fan.toml) - same file either way.
        out.contains(DECLARATION_FILE) || out.contains("fan.toml"),
        &format!("the config_path names the app's config body: {out:?}"),
    )?;
    let json = cli(bin, ws, &["start", "fan/all", "--json"])?;
    let arr: serde_json::Value =
        serde_json::from_str(json.trim()).context("fan-out json parses")?;
    let arr = arr.as_array().context("fan-out --json is an array")?;
    expect(arr.len() == 2, &format!("two entries, got {}", arr.len()))?;
    for p in arr {
        for f in ["name", "config_path", "pid", "status"] {
            expect(p.get(f).is_some(), &format!("fan-out json has {f}: {p}"))?;
        }
    }

    step("RDF5b. a partial fan-out failure exits non-zero and lists the failing program");
    // `bad` exits before its (short) startsecs, so the `start <app>` wait sees it
    // as not-running and must report the app as failed.
    std::fs::write(
        ws.root.join("fan-app").join(DECLARATION_FILE),
        format!(
            "[app]\nrestart = \"always\"\n\n[program.fa]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n\n[program.fb]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n"
        ),
    )?;
    std::fs::write(
        ws.root.join("mixed-app").join(DECLARATION_FILE),
        format!(
            "[app]\nrestart = \"no\"\n\n[program.ok]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n\n[program.bad]\ncommand = \"{sleep_s}\"\nargs = [\"0.05\"]\nstartsecs = 2.0\n"
        ),
    )?;
    cli(
        bin,
        ws,
        &[
            "compose",
            ws.root.join("mixed-app").to_str().unwrap(),
            "--name",
            "mixed",
        ],
    )?;
    cli(bin, ws, &["apply", "mixed/all"])?;
    let (ok, code, combined) = cli_try(bin, ws, &["start", "mixed/all"])?;
    expect(
        !ok && code != 0,
        &format!("a partial fan-out failure exits non-zero, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("bad"),
        &format!("the failure lists the failing program: {combined:?}"),
    )?;
    expect(
        combined.contains("ok"),
        &format!("the successful program is still reported: {combined:?}"),
    )?;

    step("RDF6. a single-program `start` blocks until the startup judgement returns");
    std::fs::write(
        ws.root.join("slow-app").join(DECLARATION_FILE),
        format!(
            "[app]\nrestart = \"no\"\n\n[program.slow]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 1.5\n"
        ),
    )?;
    cli(
        bin,
        ws,
        &[
            "compose",
            ws.root.join("slow-app").to_str().unwrap(),
            "--name",
            "slow",
        ],
    )?;
    cli(bin, ws, &["apply", "slow/all"])?;
    // `restart = "no"`: the app is registered but not started, so the
    // `start` below is the first start and its 1.5s startsecs is a pure wait.
    expect(
        pid_of(ws, "slow")?.is_none(),
        "slow is registered but stopped",
    )?;
    let t0 = Instant::now();
    let out = cli(bin, ws, &["start", "slow"])?;
    let elapsed = t0.elapsed();
    expect(
        elapsed >= Duration::from_millis(1400),
        &format!("start blocked for the 1.5s startsecs (took {elapsed:?})"),
    )?;
    expect(
        out.contains("pid=") && out.contains("slow"),
        &format!("the blocked start still reports the result: {out:?}"),
    )?;

    // -- 8.2: failures leave no residue -------------------------------------

    step("RDF7. a command that cannot be resolved exits 2 with no residue");
    let (ok, code, combined) =
        cli_try(bin, ws, &["run", "--", "definitely-not-a-real-cmd", "--x"])?;
    expect(
        !ok && code == 2,
        &format!("unresolvable command exits 2, got {code}: {combined:?}"),
    )?;
    expect_no_residue(ws, "definitely-not-a-real-cmd")?;

    step("RDF8. a program that exits before startsecs fails with no residue");
    let (ok, code, combined) =
        cli_try(bin, ws, &["run", "--", &sleep_s, "0.05", "--name", "flaky"])?;
    expect(!ok, &format!("early-exit ad-hoc fails: {combined:?}"))?;
    expect(code != 0, &format!("non-zero exit, got {code}"))?;
    expect(
        combined.contains("startsecs") || combined.contains("startup"),
        &format!("the error names the startup failure: {combined:?}"),
    )?;
    expect_no_residue(ws, "flaky")?;

    step("RDF9. a cross-app program-name collision is refused with no residue");
    // `owner` is a separate app that owns the program name `clash`; an ad-hoc
    // `--name clash` collides with ANOTHER app and must be refused
    // (control-plane spec: 名称冲突被拒绝 — 与其他应用冲突).
    std::fs::create_dir_all(ws.root.join("owner-app"))?;
    std::fs::write(
        ws.root.join("owner-app").join(DECLARATION_FILE),
        format!("[program.clash]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n"),
    )?;
    cli(
        bin,
        ws,
        &[
            "compose",
            ws.root.join("owner-app").to_str().unwrap(),
            "--name",
            "owner",
        ],
    )?;
    cli(bin, ws, &["apply", "owner/all"])?;
    let (ok, code, combined) =
        cli_try(bin, ws, &["run", "--", &sleep_s, "302", "--name", "clash"])?;
    expect(
        !ok && code != 0,
        &format!("cross-app colliding --name is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("already registered"),
        &format!("the error explains the collision: {combined:?}"),
    )?;
    expect(
        combined.contains("clash") && combined.contains("--name"),
        &format!("the error names the colliding program and the escape: {combined:?}"),
    )?;
    expect_no_residue(ws, "clash")?;

    step("RDF9b. a same-name ad-hoc re-submission is refused by default (no --force)");
    // `web` was ad-hoc registered in RDF1 and is running. Re-submitting it
    // without `--force` is a conflict with zero side effects
    // (app-registry: run ad-hoc 同名应用拦截; task 4.2).
    let web_pid = pid_of(ws, "web")?.expect("web is running");
    let web_before = std::fs::read_to_string(apps.join("adhoc/web.toml"))?;
    let web_mtime = std::fs::metadata(apps.join("adhoc/web.toml"))?.modified()?;
    let files_before = app_dir_files(ws);
    for (label, args) in [
        (
            "changed args",
            vec!["run", "--", &sleep_s, "303", "--name", "web"],
        ),
        (
            "identical args",
            vec!["run", "--", &sleep_s, "300", "--name", "web"],
        ),
        (
            "--restart=no",
            vec![
                "run",
                "--",
                &sleep_s,
                "303",
                "--name",
                "web",
                "--restart=no",
            ],
        ),
        (
            "--cmd form",
            vec!["run", "--cmd", &format!("{sleep_s} 303"), "--name", "web"],
        ),
    ] {
        let (ok, code, combined) = cli_try(bin, ws, &args)?;
        expect(
            !ok && code != 0,
            &format!("a same-name re-run ({label}) is refused, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("web") && combined.contains("--force"),
            &format!("the refusal ({label}) names the app and --force: {combined:?}"),
        )?;
        expect(
            std::fs::read_to_string(apps.join("adhoc/web.toml"))? == web_before,
            &format!("the refusal ({label}) left the record bytes unchanged"),
        )?;
        expect(
            std::fs::metadata(apps.join("adhoc/web.toml"))?.modified()? == web_mtime,
            &format!("the refusal ({label}) left the record mtime unchanged"),
        )?;
        expect(
            pid_of(ws, "web")? == Some(web_pid),
            &format!("the refusal ({label}) did not restart the process"),
        )?;
        if cfg!(unix) {
            expect(
                pid_alive(web_pid),
                &format!("the running process ({web_pid}) is alive after {label}"),
            )?;
        }
    }
    expect(
        app_dir_files(ws) == files_before,
        &format!("refusals left app_dir untouched: {:?}", app_dir_files(ws)),
    )?;
    expect(
        apps.join("adhoc/web.toml").is_file() && !apps.join("adhoc/web.toml.pending").exists(),
        "the refusals left the record in place and no placeholder",
    )?;

    step("RDF9c. --force with different content on a running app rewrites and restarts");
    // 5.1: the record is fully rewritten, the old pid disappears (or is
    // replaced) and `ps` reflects the new definition.
    let out = cli(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "303", "--name", "web"],
    )?;
    expect(
        out.contains("started") && out.contains("pid:"),
        &format!("a forced overwrite reports the new pid: {out:?}"),
    )?;
    let web_text = std::fs::read_to_string(apps.join("adhoc/web.toml"))?;
    expect(
        web_text.contains("303") && web_text.contains("args"),
        &format!("the record was rewritten from the new command line: {web_text:?}"),
    )?;
    let new_pid = wait_running(ws, "web")?;
    expect(
        new_pid != web_pid,
        "the forced overwrite replaced the process (new pid)",
    )?;
    if cfg!(unix) {
        expect(
            !pid_alive(web_pid),
            &format!("the previous process ({web_pid}) was stopped"),
        )?;
    }
    let table = cli(bin, ws, &["ps"])?;
    let web_row = table
        .lines()
        .find(|l| l.split_whitespace().next() == Some("web"))
        .unwrap_or("");
    expect(
        web_row.contains(&new_pid.to_string()),
        &format!("`ps` shows the new pid: {web_row:?}"),
    )?;
    expect(
        !apps.join("adhoc/web.toml.pending").exists(),
        "the forced overwrite left no placeholder",
    )?;

    step("RDF9d. --force with identical content does nothing at all");
    // 5.2 / D6: bytes, mtime and pid are untouched, no stop/spawn happens,
    // and the CLI prints the fixed hint with exit 0.
    let text_now = std::fs::read_to_string(apps.join("adhoc/web.toml"))?;
    let mtime_now = std::fs::metadata(apps.join("adhoc/web.toml"))?.modified()?;
    let out = cli(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "303", "--name", "web"],
    )?;
    expect(
        out.contains("配置无修改，不做任何动作"),
        &format!("the unchanged force run prints the fixed hint: {out:?}"),
    )?;
    expect(
        !out.contains("started"),
        &format!("the unchanged force run reports no start: {out:?}"),
    )?;
    expect(
        std::fs::read_to_string(apps.join("adhoc/web.toml"))? == text_now,
        "the unchanged force run left the record bytes unchanged",
    )?;
    expect(
        std::fs::metadata(apps.join("adhoc/web.toml"))?.modified()? == mtime_now,
        "the unchanged force run left the record mtime unchanged",
    )?;
    expect(
        pid_of(ws, "web")? == Some(new_pid),
        "the unchanged force run left the pid unchanged",
    )?;
    if cfg!(unix) {
        expect(
            pid_alive(new_pid),
            &format!("the running process ({new_pid}) is still alive"),
        )?;
    }
    expect(
        !apps.join("adhoc/web.toml.pending").exists(),
        "the unchanged force run wrote no placeholder",
    )?;

    step("RDF9e. --force --restart=no with different content stops without starting");
    // 5.5: the record is rewritten, the old process stops, the new definition
    // is not pulled up.
    let out = cli(
        bin,
        ws,
        &[
            "run",
            "--force",
            "--",
            &sleep_s,
            "304",
            "--name",
            "web",
            "--restart=no",
        ],
    )?;
    expect(
        !out.contains("配置无修改"),
        &format!("a changed force --restart=no is not a no-op: {out:?}"),
    )?;
    let text_no = std::fs::read_to_string(apps.join("adhoc/web.toml"))?;
    expect(
        text_no.contains("304") && text_no.contains("restart = \"no\""),
        &format!("the record was rewritten with restart = no: {text_no:?}"),
    )?;
    expect(
        pid_of(ws, "web")?.is_none(),
        "force --restart=no stops the old process and starts nothing",
    )?;
    wait_state_in(ws, "web", &["stopped"])?;
    expect(
        !apps.join("adhoc/web.toml.pending").exists(),
        "force --restart=no left no placeholder",
    )?;
    // Same definition again: no-op, still stopped.
    let out = cli(
        bin,
        ws,
        &[
            "run",
            "--force",
            "--",
            &sleep_s,
            "304",
            "--name",
            "web",
            "--restart=no",
        ],
    )?;
    expect(
        out.contains("配置无修改，不做任何动作"),
        &format!("the unchanged force --restart=no prints the hint: {out:?}"),
    )?;
    expect(
        pid_of(ws, "web")?.is_none(),
        "an unchanged force run never pulls a stopped app up",
    )?;

    step("RDF9f. --force on a registered-but-stopped app with a difference starts it");
    // 5.3: registered with --restart=no, then forced with different content:
    // the record is rewritten and the program is pulled up.
    cli(
        bin,
        ws,
        &[
            "run",
            "--",
            &sleep_s,
            "305",
            "--name",
            "idle",
            "--restart=no",
        ],
    )?;
    expect(pid_of(ws, "idle")?.is_none(), "idle starts stopped")?;
    let idle_cfg = apps.join("adhoc/idle.toml");
    let idle_before = std::fs::read_to_string(&idle_cfg)?;
    let out = cli(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "306", "--name", "idle"],
    )?;
    expect(
        out.contains("started"),
        &format!("the forced overwrite starts the stopped app: {out:?}"),
    )?;
    let idle_text = std::fs::read_to_string(&idle_cfg)?;
    expect(
        idle_text != idle_before && idle_text.contains("306"),
        "the record was rewritten from the new command line",
    )?;
    let idle_pid = wait_running(ws, "idle")?;
    expect(
        out.contains(&idle_pid.to_string()),
        &format!("the reported pid is the live one ({idle_pid})"),
    )?;

    step("RDF9g. --force on a registered-but-stopped app with no difference is a no-op");
    // 5.4: nothing is written and the program stays stopped.
    cli(bin, ws, &["stop", "idle"])?;
    wait_state_in(ws, "idle", &["stopped"])?;
    let idle_text_now = std::fs::read_to_string(&idle_cfg)?;
    let idle_mtime = std::fs::metadata(&idle_cfg)?.modified()?;
    let out = cli(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "306", "--name", "idle"],
    )?;
    expect(
        out.contains("配置无修改，不做任何动作"),
        &format!("the unchanged force run prints the hint: {out:?}"),
    )?;
    expect(
        std::fs::read_to_string(&idle_cfg)? == idle_text_now,
        "the unchanged force run left the record unchanged",
    )?;
    expect(
        std::fs::metadata(&idle_cfg)?.modified()? == idle_mtime,
        "the unchanged force run left the record mtime unchanged",
    )?;
    expect(
        pid_of(ws, "idle")?.is_none(),
        "the unchanged force run did not pull the stopped app up",
    )?;
    expect(
        idle_cfg.is_file() && !apps.join("adhoc/idle.toml.pending").exists(),
        "the unchanged force run left the record in place and no placeholder",
    )?;

    step("RDF9h. --force does not bypass a cross-app program-name collision");
    // 5.6a: `clash` belongs to app `owner`; --force must still be refused and
    // must not write anything.
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "302", "--name", "clash"],
    )?;
    expect(
        !ok && code != 0,
        &format!("--force on a cross-app collision is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("owner") || combined.contains("already registered"),
        &format!("the error explains the collision: {combined:?}"),
    )?;
    expect_no_residue(ws, "clash")?;

    step("RDF9j. a --force overwrite whose new process fails startup keeps the new record");
    // 5.7 / D7: structured error, the failed new process is stopped, no
    // `.pending` residue, and the landed record stays (no rollback).
    cli(
        bin,
        ws,
        &[
            "run",
            "--",
            &sleep_s,
            "308",
            "--name",
            "doomed",
            "--restart=no",
        ],
    )?;
    let doomed_cfg = apps.join("adhoc/doomed.toml");
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "0.05", "--name", "doomed"],
    )?;
    expect(
        !ok && code != 0,
        &format!("the failing forced start exits non-zero, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("startsecs") || combined.contains("startup"),
        &format!("the error names the startup failure: {combined:?}"),
    )?;
    let doomed_text = std::fs::read_to_string(&doomed_cfg)?;
    expect(
        doomed_text.contains("0.05"),
        "the new record was landed before the startup judgement (no rollback)",
    )?;
    expect(
        pid_of(ws, "doomed")?.is_none(),
        "the failed new process was stopped",
    )?;
    expect(
        !apps.join("adhoc/doomed.toml.pending").exists(),
        "the failed forced start left no placeholder",
    )?;

    step("RDF9k. --json carries `unchanged` and the pid for both force outcomes");
    // 5.8: a changed overwrite reports status started + the new pid; an
    // identical overwrite reports unchanged:true and the existing pid.
    let out = cli(
        bin,
        ws,
        &["run", "--json", "--", &sleep_s, "310", "--name", "jf"],
    )?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).context("jf json parses")?;
    let jf_pid = v["pid"].as_u64().context("jf initial pid")? as u32;
    expect(
        v["status"] == "started",
        &format!("the initial run is started: {out:?}"),
    )?;
    let out = cli(
        bin,
        ws,
        &[
            "run", "--json", "--force", "--", &sleep_s, "311", "--name", "jf",
        ],
    )?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).context("jf changed json")?;
    expect(
        v["status"] == "started",
        &format!("the changed forced run reports started: {out:?}"),
    )?;
    expect(
        v.get("unchanged").is_none(),
        &format!("a changed forced run is not marked unchanged: {out:?}"),
    )?;
    let jf_pid2 = v["pid"].as_u64().context("jf new pid")? as u32;
    expect(
        jf_pid2 != jf_pid,
        &format!("the changed forced run reports the new pid ({jf_pid2}): {out:?}"),
    )?;
    let out = cli(
        bin,
        ws,
        &[
            "run", "--json", "--force", "--", &sleep_s, "311", "--name", "jf",
        ],
    )?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).context("jf unchanged json")?;
    expect(
        v["unchanged"] == true && v["status"] == "unchanged",
        &format!("the identical forced run is marked unchanged: {out:?}"),
    )?;
    expect(
        v["pid"].as_u64() == Some(u64::from(jf_pid2)),
        &format!("the unchanged run reports the existing pid ({jf_pid2}): {out:?}"),
    )?;
    expect(
        v["name"] == "jf"
            && v["config_path"]
                .as_str()
                .is_some_and(|c| c.ends_with("jf.toml")),
        &format!("the unchanged json carries name/config_path: {out:?}"),
    )?;
    expect(
        pid_of(ws, "jf")? == Some(jf_pid2),
        "the unchanged forced run left the process alone",
    )?;

    step("RDF10. the reserved `all` name is refused with no residue");
    let (ok, _code, combined) = cli_try(bin, ws, &["run", "--", &sleep_s, "303", "--name", "all"])?;
    expect(!ok, "run --name all is refused")?;
    expect(
        combined.contains("reserved"),
        &format!("the error explains the reserved word: {combined:?}"),
    )?;
    expect_no_residue(ws, "all")?;

    // -- 8.3: atomic landing ------------------------------------------------

    step("RDF11. mid-flight reload sees no half-written registration");
    let atomic_out = ws.root.join("atomic.out");
    let atomic_log = std::fs::File::create(&atomic_out)?;
    let mut atomic = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .args(["run", "--", &sleep_s, "400", "--name", "atomic"])
        .stdout(Stdio::from(atomic_log))
        .stderr(Stdio::null())
        .spawn()
        .context("spawn the atomic ad-hoc run")?;
    // The startup window is the built-in 3s startsecs: sample it mid-flight.
    std::thread::sleep(Duration::from_millis(800));
    expect(
        !apps.join("adhoc/atomic.toml").exists(),
        "no .toml record while the startup judgement is still pending",
    )?;
    expect(
        apps.join("adhoc/atomic.toml.pending").is_file(),
        "the placeholder exists mid-flight (a scanner cannot see it as a record)",
    )?;
    // The registry half of `ps --all` must not see the placeholder: the app
    // only appears in the live projection (staged programs are deliberately
    // visible there for the startup wait), never as a `not-applied` registry
    // entry — a scanner of `app_dir` sees no record.
    let listed = cli(bin, ws, &["ps", "--all"])?;
    expect(
        !listed
            .lines()
            .any(|l| l.starts_with("atomic ") && l.contains("not-applied")),
        &format!("`ps --all` has no registry entry for the in-flight app: {listed:?}"),
    )?;
    let listed_json: serde_json::Value =
        serde_json::from_str(&cli(bin, ws, &["ps", "--all", "--out", "json"])?)?;
    expect(
        listed_json["registry"]
            .as_array()
            .map(|a| !a.iter().any(|r| r["name"] == "atomic"))
            .unwrap_or(true),
        &format!("the registry array excludes the in-flight app: {listed_json}"),
    )?;
    let pending: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    expect(
        pending["programs"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(true),
        "the in-flight app is not in pending",
    )?;
    // A reload mid-flight must not disturb the staging.
    cli(bin, ws, &["config", "--reload"])?;
    let status = atomic.wait()?;
    expect(
        status.success(),
        &format!("the ad-hoc run still succeeds after the mid-flight reload ({status})"),
    )?;
    expect(
        apps.join("adhoc/atomic.toml").is_file()
            && !apps.join("adhoc/atomic.toml.pending").exists(),
        "the placeholder was renamed onto the record",
    )?;
    let atomic_text = std::fs::read_to_string(&atomic_out).unwrap_or_default();
    expect(
        atomic_text.contains("atomic") && atomic_text.contains("pid:"),
        &format!("the completed run reported its result: {atomic_text:?}"),
    )?;

    // -- 8.5: health probe progress and judgement ---------------------------

    if cfg!(unix) {
        step("RDF12. a health-probed ad-hoc run streams progress and returns the pid");
        let body = serde_json::json!({
            "name": "healthy",
            "command": sleep_s,
            "args": ["300"],
            "health_check": "/bin/sh -c true",
        });
        let (code, stream) = post_ndjson(ws, "/v1/run", &body)?;
        expect(
            code == 200,
            &format!("the health run answers 200, got {code}"),
        )?;
        expect(
            stream.contains("\"phase\":\"staged\"") && stream.contains("estimate_secs"),
            &format!("the stream carries the staged frame with an estimate: {stream:?}"),
        )?;
        expect(
            stream.contains("waiting_health"),
            &format!("the stream carries the waiting_health frame: {stream:?}"),
        )?;
        let terminal = last_ndjson_frame(&stream).context("a terminal frame exists")?;
        expect(
            terminal.get("ok").and_then(|o| o.as_bool()) == Some(true),
            &format!("the terminal frame reports success: {terminal}"),
        )?;
        let hpid = terminal.get("pid").and_then(|p| p.as_u64());
        expect(
            hpid.is_some(),
            &format!("the terminal frame carries a pid: {terminal}"),
        )?;
        expect(
            apps.join("adhoc/healthy.toml").is_file(),
            "the health-probed app landed after the first successful probe",
        )?;

        step("RDF13. a health probe that never passes fails with no residue");
        let body = serde_json::json!({
            "name": "sickly",
            "command": sleep_s,
            "args": ["300"],
            "health_check": "/bin/sh -c false",
        });
        let t0 = Instant::now();
        let (code, stream) = post_ndjson(ws, "/v1/run", &body)?;
        let elapsed = t0.elapsed();
        expect(
            code == 200,
            &format!("the failing health run answers 200, got {code}"),
        )?;
        let terminal = last_ndjson_frame(&stream).context("a terminal frame exists")?;
        expect(
            terminal.get("ok").and_then(|o| o.as_bool()) == Some(false),
            &format!("the terminal frame reports failure: {terminal}"),
        )?;
        expect(
            terminal.get("phase").and_then(|p| p.as_str()) == Some("timeout"),
            &format!("the failure is the health window timing out: {terminal}"),
        )?;
        expect(
            elapsed >= Duration::from_secs(20),
            &format!("it waited out the health window (took {elapsed:?})"),
        )?;
        expect_no_residue(ws, "sickly")?;
        expect(
            pid_of(ws, "sickly")?.is_none(),
            "the failed health program was stopped and dropped",
        )?;
    } else {
        println!("    (windows: health-probe scenarios need /bin/sh; skipping)");
    }

    step("RDF13b. without a health probe the endpoint emits no intermediate frame");
    let body = serde_json::json!({
        "name": "plain",
        "command": sleep_s,
        "args": ["300"],
    });
    let (code, stream) = post_ndjson(ws, "/v1/run", &body)?;
    expect(
        code == 200,
        &format!("the plain run answers 200, got {code}"),
    )?;
    let frames: Vec<serde_json::Value> = stream
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    expect(
        frames.len() == 1,
        &format!("exactly one (terminal) frame without a health check: {stream:?}"),
    )?;
    expect(
        frames[0].get("ok").and_then(|o| o.as_bool()) == Some(true),
        &format!("the terminal frame reports success: {}", frames[0]),
    )?;
    expect(
        apps.join("adhoc/plain.toml").is_file(),
        "the plain app landed",
    )?;

    step("RDF13c. an unusable app_dir refuses before starting any process");
    // Point a fresh daemon's app_dir underneath a regular file: creating the
    // directory fails deterministically (root- or permission-independent), so
    // the placeholder can never be established. The endpoint must report a
    // stage error and start nothing (app-registry spec: 占位建立失败不启动进程).
    let blocker = ws.root.join("blocker");
    std::fs::write(&blocker, "not a directory")?;
    let ro_apps = blocker.join("apps");
    let ro_cfg = ws.root.join("daemon-ro.toml");
    // A raw file path is only an endpoint on unix; on Windows the IPC form
    // is a named pipe, so give the read-only daemon its own pipe name.
    let ro_endpoint = if cfg!(unix) {
        ws.root.join("daemon-ro.sock")
    } else {
        PathBuf::from(format!(r"\\.\pipe\ak-e2e-ro-{}.sock", std::process::id()))
    };
    let ro_logs = ws.root.join("logs").to_string_lossy().replace('\\', "/");
    std::fs::write(
        &ro_cfg,
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{ro_logs}\"\nlog_level = \"warn\"\napp_dir = \"{}\"\n",
            ro_apps.display().to_string().replace('\\', "/"),
            socket = socket_toml_value(&ro_endpoint),
        ),
    )?;
    let mut ro_daemon = spawn_daemon_at(bin, &ro_cfg, &ro_endpoint)?;
    let (code, body) = post_ndjson_at(
        &ro_endpoint,
        "/v1/run",
        &serde_json::json!({ "name": "ro", "command": sleep_s, "args": ["300"] }),
    )?;
    expect(
        code == 500 || code == 400,
        &format!("the unusable app_dir answers an error status, got {code}: {body:?}"),
    )?;
    expect(
        body.contains("placeholder") || body.contains("app_dir") || body.contains("create"),
        &format!("the error names the write failure: {body:?}"),
    )?;
    expect(
        !ro_apps.exists(),
        "no app_dir was created under the blocker",
    )?;
    expect(
        pid_of_at(&ro_endpoint, "ro")?.is_none(),
        "no process was started when the placeholder could not be written",
    )?;
    shutdown_daemon_at(&ro_endpoint, &mut ro_daemon);

    step("RDF13d. --force refuses to overwrite an external deployment config");
    // 5.6b: `ext.toml` is a link to a config OUTSIDE app_dir; --force must
    // refuse and leave the target byte-identical. This runs after the
    // pending-sensitive scenarios (a not-applied app would show up as new).
    let ext_target = ws.root.join("external-web.toml");
    let ext_text =
        format!("[program.ext]\ncommand = \"{sleep_s}\"\nargs = [\"300\"]\nstartsecs = 0.2\n");
    std::fs::write(&ext_target, &ext_text)?;
    link_registration(&ext_target, &apps.join("ext.toml"))?;
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--force", "--", &sleep_s, "307", "--name", "ext"],
    )?;
    expect(
        !ok && code != 0,
        &format!("--force on an external registration is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("ext"),
        &format!("the refusal names the app: {combined:?}"),
    )?;
    expect(
        std::fs::read_to_string(&ext_target)? == ext_text,
        "the external config is untouched",
    )?;
    expect(
        apps.join("ext.toml").is_file(),
        "the registration link is still in place",
    )?;
    expect(
        !apps.join("ext.toml.pending").exists(),
        "the refused overwrite left no placeholder",
    )?;
    // Remove the registration again: the scenarios below (residual state)
    // assert on the live registry and must not see a new app.
    std::fs::remove_file(apps.join("ext.toml"))?;
    std::fs::remove_file(&ext_target)?;

    // -- 8.6: partial failure + residual state ------------------------------

    if cfg!(unix) {
        step("RDF14. a failed rename keeps the process and prints the full config");
        // Simulate an unwritable TARGET (robust even as root): a directory named
        // `<name>.toml` makes the same-directory rename fail with EISDIR after
        // startup already succeeded — exactly the partial-failure path.
        std::fs::create_dir_all(apps.join("adhoc/weird.toml"))?;
        let (ok, code, combined) =
            cli_try(bin, ws, &["run", "--", &sleep_s, "400", "--name", "weird"])?;
        expect(
            !ok && code != 0,
            &format!("the partial failure exits non-zero, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("registration was not written"),
            &format!("it explains the process is running but unregistered: {combined:?}"),
        )?;
        expect(
            combined.contains("command")
                && combined.contains("args")
                && combined.contains("work_dir"),
            &format!("it prints the full configuration to land by hand: {combined:?}"),
        )?;
        let weird_pid = pid_of(ws, "weird")?.expect("the process was kept running");
        expect(
            apps.join("adhoc/weird.toml.pending").is_file(),
            "the placeholder is kept for diagnosis",
        )?;

        step("RDF15. a re-run detects the residual state and asks (non-TTY refuses)");
        let (ok, code, combined) =
            cli_try(bin, ws, &["run", "--", &sleep_s, "400", "--name", "weird"])?;
        expect(
            !ok && code != 0,
            &format!("a non-interactive re-run refuses, got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("already running") && combined.contains("not registered"),
            &format!("it reports the residual state: {combined:?}"),
        )?;
        expect(
            pid_of(ws, "weird")? == Some(weird_pid),
            "the refusal did not restart the process",
        )?;
        expect(
            !apps.join("adhoc/weird.toml").is_file(),
            "the refusal wrote no record",
        )?;

        step("RDF16. confirming the residual re-lands the record without restarting");
        std::fs::remove_dir(apps.join("adhoc/weird.toml"))?;
        let cmd = format!(
            "{} --config {} run -- {} 400 --name weird",
            bin.display(),
            ws.config_arg(),
            sleep_s
        );
        let mut child = Command::new("script")
            .args(["-qec", &cmd, "/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("spawn the residual run under a pty")?;
        {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .expect("piped stdin")
                .write_all(b"y\n")?;
        }
        let confirm = child.wait_with_output()?;
        let confirm_text = format!(
            "{}{}",
            String::from_utf8_lossy(&confirm.stdout),
            String::from_utf8_lossy(&confirm.stderr)
        );
        expect(
            confirm.status.success(),
            &format!("the confirmed residual exits 0: {confirm_text:?}"),
        )?;
        expect(
            confirm_text.contains("registered"),
            &format!("the confirmation reports the registration: {confirm_text:?}"),
        )?;
        expect(
            apps.join("adhoc/weird.toml").is_file()
                && !apps.join("adhoc/weird.toml.pending").exists(),
            "the record landed and the placeholder is gone",
        )?;
        expect(
            pid_of(ws, "weird")? == Some(weird_pid),
            "the confirmed commit reused the running process (pid unchanged)",
        )?;
    } else {
        println!("    (windows: the residual-confirmation scenario needs a pty; skipping)");
    }

    // -- default app_dir name (configuration spec) --------------------------

    step("RDF17. the built-in app_dir default is app.d");
    let defaults = ws.root.join("defaults");
    std::fs::create_dir_all(&defaults)?;
    let dcfg = defaults.join("daemon.toml");
    std::fs::write(&dcfg, "[daemon]\n")?;
    let out = cli_cfg(bin, &dcfg, &["config", "--get", "app_dir"])?;
    expect(
        out.trim() == "app.d",
        &format!("config --get app_dir answers app.d, got {out:?}"),
    )?;

    let _ = &mut *daemon;
    Ok(())
}

// -- compose up scenario group (add-compose-up) -------------------------------

/// A `appkeeper.toml` declaration for a project directory: `<p>_web`
/// (priority 10) → `<p>_worker` (depends_on) → `<p>_opt` (unless-stopped);
/// everything sleeps, so the startup judgement is startsecs only. Program
/// names carry the prefix because they are globally unique across apps.
fn write_compose_declaration(dir: &Path, p: &str, sleep: &str, startsecs: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join(DECLARATION_FILE),
        format!(
            "[app]\npriority = 10\n\n\
             [program.{p}_web]\ncommand = \"{sleep}\"\nargs = [\"100000\"]\nstartsecs = {startsecs}\nrestart = \"always\"\n\n\
             [program.{p}_worker]\ncommand = \"{sleep}\"\nargs = [\"100000\"]\nstartsecs = {startsecs}\nrestart = \"always\"\ndepends_on = [\"{p}_web\"]\n\n\
             [program.{p}_opt]\ncommand = \"{sleep}\"\nargs = [\"100000\"]\nstartsecs = {startsecs}\nrestart = \"unless-stopped\"\n"
        ),
    )?;
    Ok(())
}

/// The record mtime for the "nothing was written" assertions.
fn mtime_of(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH)
}

/// Run a command line under a pty (`script -qefc`), feeding `input` on the
/// terminal stdin. Returns (success, combined output). The caller gates on
/// `cfg!(unix)` (the residual-confirmation scenario in RDF16 uses the same
/// wrapper); on unix `script` ships with util-linux/bsdutils everywhere the
/// daemon builds.
fn run_pty(cmd: &str, input: &[u8]) -> Result<(bool, String)> {
    let mut child = Command::new("script")
        .args(["-qefc", cmd, "/dev/null"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn under a pty")?;
    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(input)?;
    }
    let out = child.wait_with_output()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), text))
}

/// Like [`run_pty`], but waits for the run to signal readiness (a marker file)
/// before typing Ctrl+C (`0x03`) into the pty and lets `ak dev` exit on its
/// own; returns `(exit_code, combined_output)`.
#[cfg(unix)]
fn run_pty_wait_then_ctrl_c(
    cmd: &str,
    ready: &Path,
    timeout: Duration,
) -> Result<(Option<i32>, String)> {
    use std::io::{Read, Write};
    let mut child = Command::new("script")
        .args(["-qefc", cmd, "/dev/null"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn under a pty")?;
    let deadline = Instant::now() + timeout;
    while !ready.exists() {
        if let Some(status) = child.try_wait()? {
            bail!("the pty command exited before the ready marker ({status})");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "timed out waiting for the pty ready marker {}",
                ready.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut stdin = child.stdin.take().context("piped pty stdin")?;
    stdin.write_all(b"\x03")?;
    stdin.flush()?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out waiting for `ak dev` to exit after Ctrl+C");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(stdin);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    Ok((
        status.code(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        ),
    ))
}

// -- standalone programs (add-standalone-programs) ---------------------------

/// The standalone-program acceptance matrix (add-standalone-programs 7.2):
/// run registration and auto-naming, explicit conflicts, the removed `--app`
/// flag, `--force` overwrite/no-op, old-format `adhoc/` records, the unified
/// target grammar, and the app-fan-out exclusion. It uses the regular
/// workspace so app targets (`<program>`, `<app>/<program>`, `<app>/all`) are
/// exercised next to the standalone records.
fn standalone_pass(bin: &Path) -> Result<()> {
    let ws = setup_workspace("standalone")?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = standalone_scenarios(bin, &ws);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn standalone_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let stem = sleep
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "program".to_string());
    let apps = ws.root.join("apps");

    step("SA1. `run` registers a standalone program; a second run dedupes `<stem>-N`");
    let out = cli(bin, ws, &["run", "--", &sleep_s, "100000"])?;
    expect(
        out.contains("standalone program") && out.contains(&stem) && out.contains("started"),
        &format!("the run report names the standalone program: {out:?}"),
    )?;
    let stem_cfg = apps.join("adhoc").join(format!("{stem}.toml"));
    expect(stem_cfg.is_file(), "the record landed in app_dir/adhoc/")?;
    expect(
        !apps.join(format!("{stem}.toml")).exists(),
        "nothing was written at the app_dir top level",
    )?;
    wait_running(ws, &stem)?;
    // Projection: standalone flag + empty app (never a forged app name).
    let v: serde_json::Value = serde_json::from_str(&api(ws, &format!("/v1/programs/{stem}"))?)?;
    expect(
        v.get("standalone").and_then(|s| s.as_bool()) == Some(true),
        &format!("the projection marks it standalone: {v}"),
    )?;
    expect(
        v.get("app").and_then(|a| a.as_str()) == Some(""),
        &format!("the projection carries an empty app: {v}"),
    )?;

    let out = cli(bin, ws, &["run", "--", &sleep_s, "100000"])?;
    let dedup = format!("{stem}-1");
    expect(
        out.contains(&dedup) && out.contains("自动命名") && out.contains(&stem),
        &format!("the second run advanced to {dedup}: {out:?}"),
    )?;
    expect(
        apps.join("adhoc").join(format!("{dedup}.toml")).is_file(),
        "the deduped record exists",
    )?;
    wait_running(ws, &dedup)?;

    step("SA2. an explicit duplicate name is a 409 with zero side effects");
    let out = cli(bin, ws, &["run", "--name", "dup", "--", &sleep_s, "100000"])?;
    expect(out.contains("started"), "dup starts")?;
    let dup_pid = wait_running(ws, "dup")?;
    let dup_cfg = apps.join("adhoc/dup.toml");
    let dup_before = std::fs::read_to_string(&dup_cfg)?;
    let (ok, code, combined) =
        cli_try(bin, ws, &["run", "--name", "dup", "--", &sleep_s, "200000"])?;
    expect(
        !ok && code != 0,
        &format!("the explicit duplicate is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("already registered") && combined.contains("--force"),
        &format!("the refusal explains the conflict and the remedy: {combined:?}"),
    )?;
    expect(
        std::fs::read_to_string(&dup_cfg)? == dup_before,
        "the refused run left the record untouched",
    )?;
    expect(
        pid_of(ws, "dup")? == Some(dup_pid),
        "the refused run did not restart the program",
    )?;
    expect(
        !apps.join("adhoc/dup.toml.pending").exists(),
        "the refused run left no placeholder",
    )?;

    step("SA3. the removed `--app` flag exits 2 with the `--name` migration hint");
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--app", "legacy-app", "--", &sleep_s, "1"],
    )?;
    expect(
        !ok && code == 2,
        &format!("run --app exits 2, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("--app") && combined.contains("--name"),
        &format!("the error points at --name: {combined:?}"),
    )?;
    expect_no_residue(ws, "legacy-app")?;

    step("SA4. `--force` overwrites a run record; identical content is a no-op");
    let out = cli(
        bin,
        ws,
        &["run", "--name", "forced", "--", &sleep_s, "100000"],
    )?;
    expect(out.contains("started"), "forced starts")?;
    let forced_pid = wait_running(ws, "forced")?;
    let forced_cfg = apps.join("adhoc/forced.toml");
    let out = cli(
        bin,
        ws,
        &[
            "run", "--force", "--name", "forced", "--", &sleep_s, "200000",
        ],
    )?;
    expect(
        out.contains("started"),
        &format!("the changed force run re-starts: {out:?}"),
    )?;
    let forced_pid2 = wait_running(ws, "forced")?;
    expect(
        forced_pid2 != forced_pid,
        "the changed force run replaced the process",
    )?;
    expect(
        std::fs::read_to_string(&forced_cfg)?.contains("200000"),
        "the record carries the new command line",
    )?;
    let out = cli(
        bin,
        ws,
        &[
            "run", "--force", "--name", "forced", "--", &sleep_s, "200000",
        ],
    )?;
    expect(
        out.contains("配置无修改，不做任何动作"),
        &format!("the identical force run is a no-op: {out:?}"),
    )?;
    expect(
        pid_of(ws, "forced")? == Some(forced_pid2),
        "the no-op force run did not restart the program",
    )?;

    step("SA5. an old-format `adhoc/` record (with [app]) loads and starts");
    let legacy_cfg = apps.join("adhoc/legacy.toml");
    std::fs::write(
        &legacy_cfg,
        format!(
            "[app]\ndesc = \"legacy record\"\nrestart = \"no\"\n\n\
             [program.legacy]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\n"
        ),
    )?;
    std::thread::sleep(Duration::from_secs(2)); // detection window
    cli(bin, ws, &["apply"])?; // load the pending standalone record
    let out = cli(bin, ws, &["start", "legacy"])?;
    expect(
        out.contains("legacy") && out.contains("pid="),
        &format!("legacy started: {out:?}"),
    )?;
    wait_running(ws, "legacy")?;
    // `ps` shows the standalone APP column as `-`.
    let table = cli(bin, ws, &["ps"])?;
    let row = table
        .lines()
        .find(|l| l.split_whitespace().next() == Some("legacy"))
        .unwrap_or_default();
    let cols: Vec<&str> = row.split_whitespace().collect();
    expect(
        cols.get(1) == Some(&"-"),
        &format!("the ps APP column is `-`: {row:?}"),
    )?;
    // `ps --all` labels the registry origin as `run`.
    let all = cli(bin, ws, &["ps", "--all"])?;
    let all_row = all
        .lines()
        .find(|l| l.split_whitespace().next() == Some("legacy"))
        .unwrap_or_default();
    expect(
        all_row.split_whitespace().last() == Some("run"),
        &format!("ps --all marks the origin run: {all_row:?}"),
    )?;

    step("SA6. standalone stop/start/remove and the unified target grammar");
    // solo: register → stop → start → stop → remove (record + projection gone).
    cli(
        bin,
        ws,
        &["run", "--name", "solo", "--", &sleep_s, "100000"],
    )?;
    wait_running(ws, "solo")?;
    cli(bin, ws, &["stop", "solo"])?;
    wait_state(ws, "solo", "stopped")?;
    cli(bin, ws, &["start", "solo"])?;
    wait_running(ws, "solo")?;
    cli(bin, ws, &["stop", "solo"])?;
    wait_state(ws, "solo", "stopped")?;
    let out = cli(bin, ws, &["remove", "solo"])?;
    expect(
        out.contains("generated config file removed") && out.contains("adhoc"),
        &format!("the removal names the adhoc record: {out:?}"),
    )?;
    expect(
        !apps.join("adhoc/solo.toml").exists(),
        "the solo record is gone",
    )?;
    expect(pid_of(ws, "solo")?.is_none(), "solo left the projection")?;

    // Single program (app-internal): stop/start by the bare program name.
    cli(bin, ws, &["stop", "alpha/all"])?;
    wait_state(ws, "web", "stopped")?;
    wait_state(ws, "worker", "stopped")?;
    let out = cli(bin, ws, &["start", "web"])?;
    expect(
        out.contains("web") && out.contains("pid="),
        &format!("start <program>: {out:?}"),
    )?;
    wait_running(ws, "web")?;
    // Whole app.
    let out = cli(bin, ws, &["start", "alpha/all"])?;
    expect(
        out.contains("web") && out.contains("worker"),
        &format!("start <app>/all fans out: {out:?}"),
    )?;
    wait_running(ws, "worker")?;
    // Specified program via the slash form.
    cli(bin, ws, &["stop", "alpha/worker"])?;
    wait_state(ws, "worker", "stopped")?;
    let out = cli(bin, ws, &["start", "alpha/worker"])?;
    expect(
        out.contains("worker") && out.contains("pid="),
        &format!("start <app>/<program>: {out:?}"),
    )?;
    wait_running(ws, "worker")?;
    // A bare app name is a program lookup: 404 + the `<app>/all` hint.
    let (ok, code, combined) = cli_try(bin, ws, &["start", "alpha"])?;
    expect(
        !ok && code == 1,
        &format!("a bare app name exits 1, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("alpha/all"),
        &format!("the error hints `<app>/all`: {combined:?}"),
    )?;
    // `all` alone is the reserved keyword: usage error (exit 2).
    let (ok, code, combined) = cli_try(bin, ws, &["start", "all"])?;
    expect(
        !ok && code == 2,
        &format!("`all` alone exits 2, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("reserved"),
        &format!("the error says reserved: {combined:?}"),
    )?;

    step("SA7. standalone records are not app fan-out targets");
    for path in [
        format!("/v1/apps/{stem}/start"),
        format!("/v1/apps/{stem}/remove"),
    ] {
        let (code, body) = api_checked(ws, "POST", &path, "")?;
        expect(
            code == 404,
            &format!("POST {path} is 404 for a standalone program, got {code}: {body}"),
        )?;
    }
    // A real app still fans out (the endpoint itself is alive).
    let (code, _) = api_checked(ws, "POST", "/v1/apps/alpha/restart", "")?;
    expect(
        (200..300).contains(&code),
        &format!("a real app fan-out still works, got {code}"),
    )?;

    Ok(())
}

/// add-compose-up acceptance (task 5.1) in its own workspace: the offline
/// implicit pull-up first (the adopted daemon is shut down again), then the
/// online scenarios on an explicitly spawned daemon.
fn compose_up_pass(bin: &Path) -> Result<()> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-composeup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs"] {
        std::fs::create_dir_all(root.join(d)).context("create compose-up dirs")?;
    }
    let control_socket = control_socket_in(&root);
    let webui_port = free_port()?;
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    // Explicit workspace-local state_dir — same isolation rule as everywhere
    // (harden-daemon-autostart: the derived default would be shared per user).
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.5\napp_dir = \"apps\"\n\n[webui]\nlisten = \"127.0.0.1:{webui_port}\"\n",
            socket = socket_toml_value(&control_socket),
        ),
    )?;
    let ws = Workspace {
        root,
        control_socket,
        webui_port,
    };
    let result = compose_up_scenarios(bin, &ws);
    // The daemon may be ours (spawned below) or an adopted auto-pull-up;
    // either way it dies through the control plane.
    let _ = control_http(&ws.control_socket, "POST", "/v1/shutdown", None);
    for _ in 0..60 {
        if !socket_health_ok(&ws.control_socket) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn compose_up_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let apps = ws.root.join("apps");
    let proj = ws.root.join("proj");
    let proj2 = ws.root.join("proj2");
    let take_proj = ws.root.join("take-proj");
    let fail_proj = ws.root.join("fail-proj");
    let proj_s = proj.to_string_lossy().replace('\\', "/");
    write_compose_declaration(&proj, "p0", &sleep_s, "0.2")?;
    write_compose_declaration(&proj2, "p2", &sleep_s, "0.2")?;
    write_compose_declaration(&take_proj, "t", &sleep_s, "0.2")?;
    std::fs::create_dir_all(&fail_proj)?;
    std::fs::write(
        fail_proj.join(DECLARATION_FILE),
        format!(
            "[program.f_good]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\nrestart = \"always\"\n\n\
             [program.f_bad]\ncommand = \"{sleep_s}\"\nargs = [\"0.05\"]\nstartsecs = 1.0\nrestart = \"always\"\n"
        ),
    )?;

    // -- client-side refusals (app-registry spec: 零副作用、不联系守护进程) ----

    step(
        "CU0a. missing declaration / tweak flags / reserved names refuse before any daemon contact",
    );
    // Missing declaration: the error names the searched path and states the
    // no-upward-search rule (spec scenario 找不到声明文件).
    let empty_proj = ws.root.join("empty-proj");
    std::fs::create_dir_all(&empty_proj)?;
    let empty_s = empty_proj.to_string_lossy().replace('\\', "/");
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &empty_s])?;
    expect(
        !ok && code == 2,
        &format!("a missing declaration is a config error (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains(DECLARATION_FILE) && combined.contains("does not search parent"),
        &format!("the error names the searched path and the lookup rule: {combined:?}"),
    )?;
    // Content-tuning flags are refused with the reason (spec scenario
    // 内容微调旗标被拒绝): the declaration file is the single source of truth.
    let (ok, code, combined) =
        cli_try(bin, ws, &["compose", "up", &proj_s, "--restart", "always"])?;
    expect(
        !ok && code == 2,
        &format!("a tweak flag is a usage error (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("--restart") && combined.contains("single source"),
        &format!("the refusal names the flag and the reason: {combined:?}"),
    )?;
    // The reserved `all` is refused via --name and via the directory stem
    // (spec scenario 保留字与非法名拒绝).
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &proj_s, "--name", "all"])?;
    expect(
        !ok && code == 2,
        &format!("--name all is refused (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("reserved"),
        &format!("the refusal says the name is reserved: {combined:?}"),
    )?;
    let all_proj = ws.root.join("all");
    std::fs::create_dir_all(&all_proj)?;
    std::fs::write(
        all_proj.join(DECLARATION_FILE),
        format!("[program.all_web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\n"),
    )?;
    let all_s = all_proj.to_string_lossy().replace('\\', "/");
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &all_s])?;
    expect(
        !ok && code == 2,
        &format!("a directory named `all` is refused (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("reserved"),
        &format!("the derived-name refusal says reserved: {combined:?}"),
    )?;
    // A malformed `-e` pair is a config error before any daemon contact (same
    // rule as `ak run --env`).
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &proj_s, "-e", "NOEQUALS"])?;
    expect(
        !ok && code == 2,
        &format!("a malformed -e pair is a config error (exit 2), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("K=V"),
        &format!("the refusal states the NAME=VALUE shape: {combined:?}"),
    )?;
    // `ak compose --desc X up` / `ak compose up --desc X` are a usage error:
    // the desc only rides the declaration file's `[app]` / `[program.*]`
    // tables, and the flag must not be silently ignored (app-registry spec:
    // 说明旗标在 compose up 被拒绝). The retired `--id` is refused with its
    // own `--name` hint. `--name` is the app identity and stays legal. Both
    // positions are checked.
    step("CU0b. `compose up` refuses `--desc` and the retired `--id` in both positions");
    for (flag, value) in [("--desc", "面向顾客")] {
        let (ok, code, combined) = cli_try(bin, ws, &["compose", flag, value, "up", &proj_s])?;
        expect(
            !ok && code == 2,
            &format!("`compose {flag} X up` is a usage error (exit 2), got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains(flag) && combined.contains("[app]"),
            &format!("the refusal names {flag} and the declaration `[app]` table: {combined:?}"),
        )?;
        let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &proj_s, flag, value])?;
        expect(
            !ok && code == 2,
            &format!("`compose up {flag} X` is a usage error (exit 2), got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains(flag) && combined.contains("[app]"),
            &format!("the refusal names {flag} and the declaration `[app]` table: {combined:?}"),
        )?;
    }
    for args in [
        ["compose", "--id", "proj", "up", proj_s.as_str()],
        ["compose", "up", proj_s.as_str(), "--id", "proj"],
    ] {
        let (ok, code, combined) = cli_try(bin, ws, &args)?;
        expect(
            !ok && code == 2,
            &format!("`compose ... {args:?}` refuses --id (exit 2), got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("--id") && combined.contains("--name"),
            &format!("the --id refusal names its --name successor: {combined:?}"),
        )?;
    }
    // None of the refusals contacted the daemon (the control endpoint is
    // still down) and no registration artifact exists anywhere.
    expect(
        !socket_health_ok(&ws.control_socket),
        "the client-side refusals never pulled the daemon up",
    )?;
    expect(
        app_dir_files(ws).is_empty(),
        &format!(
            "the refusals left no registration artifacts: {:?}",
            app_dir_files(ws)
        ),
    )?;

    // -- offline: the implicit pull-up (background-daemon spec) --------------

    step("CU0. offline `compose up` auto-pulls the daemon up and registers");
    expect(
        !socket_health_ok(&ws.control_socket),
        "the pass starts with no daemon",
    )?;
    let out = cli(bin, ws, &["compose", "up", &proj_s])?;
    expect(
        out.contains("daemon started in the background"),
        &format!("the auto-pull-up is reported: {out:?}"),
    )?;
    expect(
        out.contains("app[proj] registered"),
        &format!("the fresh up reports the registration: {out:?}"),
    )?;
    expect(
        apps.join("proj.toml").is_file(),
        "the record landed at the app_dir top level",
    )?;
    expect(
        !apps.join("adhoc/proj.toml").is_file(),
        "compose never writes the adhoc/ area",
    )?;
    wait_running(ws, "p0_web")?;
    wait_running(ws, "p0_worker")?;
    expect(
        api(ws, "/v1/status")?.contains("p0_web"),
        "the auto-pulled daemon serves the new app",
    )?;

    // The dev-lifecycle round (README 开发场景速览): the developer stops the
    // app for the day — the record lands in the explicit state_dir — and the
    // NEXT offline `compose up` pulls the daemon up again: the unless-stopped
    // program stays down with the notice while the boot pulls the rest per
    // policy, and the identical up never rewrites the record.
    let record0 = apps.join("proj.toml");
    let mtime0 = mtime_of(&record0);
    cli(bin, ws, &["stop", "proj", "p0_opt"])?;
    wait_state_in(ws, "p0_opt", &["stopped"])?;
    let state_text = std::fs::read_to_string(ws.root.join("state/state.json")).unwrap_or_default();
    expect(
        state_text.contains("p0_opt"),
        &format!("the user stop record landed in the explicit state_dir: {state_text:?}"),
    )?;
    cli(bin, ws, &["daemon", "shutdown"])?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while socket_health_ok(&ws.control_socket) {
        if Instant::now() > deadline {
            bail!("the auto-pulled-up daemon did not shut down");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let out = cli(bin, ws, &["compose", "up", &proj_s])?;
    expect(
        out.contains("daemon started in the background"),
        &format!("the second dev round pulls the daemon up again: {out:?}"),
    )?;
    expect(
        out.contains("p0_opt skipped")
            && out.contains("kept it stopped")
            && out.contains("ak start proj p0_opt"),
        &format!("the kept-stopped notice names the record and the pull-up hint: {out:?}"),
    )?;
    expect(
        pid_of(ws, "p0_opt")?.is_none(),
        "the stop record keeps the unless-stopped program down across the implicit pull-up",
    )?;
    expect(
        mtime_of(&record0) == mtime0,
        "the identical up never rewrites the record",
    )?;
    wait_running(ws, "p0_web")?;
    wait_running(ws, "p0_worker")?;

    // The adopted daemon is shut down again so the explicit spawn below owns
    // the control plane.
    cli(bin, ws, &["daemon", "shutdown"])?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while socket_health_ok(&ws.control_socket) {
        if Instant::now() > deadline {
            bail!("the auto-pulled-up daemon did not shut down");
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    // -- online ---------------------------------------------------------------

    let mut daemon = spawn_daemon(bin, ws)?;
    let result = compose_up_online(bin, ws, &mut daemon);
    shutdown_daemon(ws, &mut daemon);
    result
}

fn compose_up_online(bin: &Path, ws: &Workspace, daemon: &mut Daemon) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let apps = ws.root.join("apps");
    let proj2 = ws.root.join("proj2");
    let take_proj = ws.root.join("take-proj");
    let proj2_s = proj2.to_string_lossy().replace('\\', "/");
    let take_s = take_proj.to_string_lossy().replace('\\', "/");
    let fail_s = ws
        .root
        .join("fail-proj")
        .to_string_lossy()
        .replace('\\', "/");
    let record2 = apps.join("proj2.toml");

    step("CU1. fresh declaration registers in dependency order (--json passthrough)");
    let out = cli(bin, ws, &["compose", "up", &proj2_s, "--json"])?;
    let frames: Vec<serde_json::Value> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("--json passes the frame stream through as JSON lines")?;
    expect(
        frames
            .first()
            .and_then(|f| f.get("phase"))
            .and_then(|p| p.as_str())
            == Some("staged"),
        &format!("the first frame is the staged event: {out:?}"),
    )?;
    let order = |name: &str| {
        frames
            .first()
            .and_then(|f| f.get("programs"))
            .and_then(|p| p.as_array())
            .and_then(|a| a.iter().filter_map(|v| v.as_str()).position(|s| s == name))
    };
    expect(
        matches!((order("p2_web"), order("p2_worker")), (Some(w), Some(k)) if w < k),
        &format!("the staged frame lists the dependency order (web before worker): {out:?}"),
    )?;
    let terminal = frames.last().expect("at least one frame");
    expect(
        terminal.get("ok").and_then(|o| o.as_bool()) == Some(true)
            && terminal.get("app").and_then(|a| a.as_str()) == Some("proj2"),
        &format!("the terminal frame is a success for proj2: {terminal}"),
    )?;
    expect(
        terminal
            .get("config_path")
            .and_then(|c| c.as_str())
            .map(|c| c.ends_with("proj2.toml"))
            .unwrap_or(false),
        "the terminal frame names the top-level record",
    )?;
    expect(record2.is_file(), "the record landed at the top level")?;
    wait_running(ws, "p2_web")?;
    wait_running(ws, "p2_worker")?;
    wait_running(ws, "p2_opt")?;

    // `-e/--env` values feed `${NAME}` in the declaration (D8). Distinctive
    // marker values so the record assertions cannot match another field.
    let vars_proj = ws.root.join("vars-proj");
    std::fs::create_dir_all(&vars_proj)?;
    std::fs::write(
        vars_proj.join(DECLARATION_FILE),
        format!(
            "[program.vp_web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\n\
             restart = \"always\"\n\n\
             [program.vp_web.env]\nPORT = \"${{PORT}}\"\nFALLBACK = \"${{MODE:-dev}}\"\n\
             SHELL_VAR = \"${{UNSET_PORT}}\"\n"
        ),
    )?;
    let vars_s = vars_proj.to_string_lossy().replace('\\', "/");
    let vars_record = apps.join("vars-proj.toml");

    step("CU1b. `-e NAME=VALUE` substitutes `${NAME}` before parsing; unsupplied names stay");
    let out = cli(bin, ws, &["compose", "up", &vars_s, "-e", "PORT=18080"])?;
    expect(
        out.contains("app[vars-proj] registered"),
        &format!("the declaration with placeholders registers: {out:?}"),
    )?;
    let record = std::fs::read_to_string(&vars_record)?;
    expect(
        record.contains("PORT = \"18080\""),
        &format!("the -e value landed in the record: {record:?}"),
    )?;
    expect(
        record.contains("FALLBACK = \"dev\""),
        &format!("the :-default filled the unsupplied name: {record:?}"),
    )?;
    expect(
        record.contains("SHELL_VAR = \"${UNSET_PORT}\""),
        &format!("the name without a value reaches the shell verbatim: {record:?}"),
    )?;
    wait_running(ws, "vp_web")?;

    // Zero `-e` is still "no value passed" for every name: the defaults must
    // fill in exactly as they do next to a passed value. Regression: the
    // render used to skip substitution entirely when the map was empty.
    let defaults_proj = ws.root.join("defaults-proj");
    std::fs::create_dir_all(&defaults_proj)?;
    std::fs::write(
        defaults_proj.join(DECLARATION_FILE),
        format!(
            "[program.dp_web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\n\
             restart = \"always\"\n\n\
             [program.dp_web.env]\nPORT = \"${{PORT:-8000}}\"\nFALLBACK = \"${{MODE:-dev}}\"\n\
             SHELL_VAR = \"${{UNSET_PORT}}\"\n"
        ),
    )?;
    let defaults_s = defaults_proj.to_string_lossy().replace('\\', "/");

    step("CU1b'. `${NAME:-default}` applies with no `-e` at all; default-less names stay");
    let out = cli(bin, ws, &["compose", "up", &defaults_s])?;
    expect(
        out.contains("app[defaults-proj] registered"),
        &format!("the declaration with defaults registers without -e: {out:?}"),
    )?;
    let record = std::fs::read_to_string(apps.join("defaults-proj.toml"))?;
    expect(
        record.contains("PORT = \"8000\"") && record.contains("FALLBACK = \"dev\""),
        &format!("the :-defaults filled the unsupplied names: {record:?}"),
    )?;
    expect(
        record.contains("SHELL_VAR = \"${UNSET_PORT}\""),
        &format!("the default-less name reaches the shell verbatim: {record:?}"),
    )?;
    wait_running(ws, "dp_web")?;

    // Built-in declaration variables (add-declaration-builtin-vars): CURDIR
    // tracks the declaration directory, PWD the invoking cwd and USER the
    // caller; `$$` still hands `${USER}` to the program verbatim, and `-e`
    // overrides the built-in default.
    let builtin_proj = ws.root.join("builtin-proj");
    std::fs::create_dir_all(&builtin_proj)?;
    let caller_pwd = std::env::current_dir()?;
    let caller_user = ["USER", "LOGNAME"]
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()));
    let sleep_script = builtin_proj.join("sleep.sh");
    std::fs::write(
        &sleep_script,
        format!("#!/bin/sh\nexec \"{sleep_s}\" 100000\n"),
    )?;
    chmod_exec(&sleep_script)?;
    let builtin_decl = "[program.bv_web]\ncommand = \"${CURDIR}/sleep.sh\"\n\
                         work_dir = \"${PWD}\"\nstartsecs = 0.2\nrestart = \"always\"\n\n\
                         [program.bv_web.env]\nOWNER = \"${USER}\"\nESCAPED = \"$${USER}\"\n";
    std::fs::write(builtin_proj.join(DECLARATION_FILE), builtin_decl)?;
    let builtin_s = builtin_proj.to_string_lossy().replace('\\', "/");
    let builtin_record = apps.join("builtin-proj.toml");
    // TOML basic strings escape `\`; normalize both sides so the path
    // assertions hold on Windows too.
    let norm = |s: &str| s.replace("\\\\", "/").replace('\\', "/");

    step("CU1b''. built-in variables substitute CURDIR/PWD/USER; $${USER} stays literal");
    let out = cli(bin, ws, &["compose", "up", &builtin_s])?;
    expect(
        out.contains("app[builtin-proj] registered"),
        &format!("the declaration using the built-ins registers: {out:?}"),
    )?;
    let record = std::fs::read_to_string(&builtin_record)?;
    let want_command = norm(&format!(
        "command = \"{}/sleep.sh\"",
        std::fs::canonicalize(&builtin_proj)?.display()
    ));
    expect(
        norm(&record).contains(&want_command),
        &format!(
            "CURDIR resolves the command against the declaration dir (want {want_command:?}): {record:?}"
        ),
    )?;
    let want_wd = norm(&format!("work_dir = \"{}\"", caller_pwd.display()));
    expect(
        norm(&record).contains(&want_wd),
        &format!("PWD renders the caller cwd (want {want_wd:?}): {record:?}"),
    )?;
    let want_owner = match &caller_user {
        Some(u) => format!("OWNER = \"{u}\""),
        None => "OWNER = \"${USER}\"".to_string(),
    };
    expect(
        record.contains(&want_owner),
        &format!("USER renders the caller name (want {want_owner:?}): {record:?}"),
    )?;
    expect(
        record.contains("ESCAPED = \"${USER}\""),
        &format!("$${{USER}} reaches the program verbatim: {record:?}"),
    )?;
    wait_running(ws, "bv_web")?;

    // An explicit `-e CURDIR=...` wins over the built-in default.
    let override_proj = ws.root.join("builtin-override-proj");
    let alt_dir = ws.root.join("builtin-alt");
    std::fs::create_dir_all(&override_proj)?;
    std::fs::create_dir_all(&alt_dir)?;
    let alt_script = alt_dir.join("sleep.sh");
    std::fs::write(
        &alt_script,
        format!("#!/bin/sh\nexec \"{sleep_s}\" 100000\n"),
    )?;
    chmod_exec(&alt_script)?;
    std::fs::write(
        override_proj.join(DECLARATION_FILE),
        "[program.ov_web]\ncommand = \"${CURDIR}/sleep.sh\"\nstartsecs = 0.2\n\
         restart = \"always\"\n",
    )?;
    let override_s = override_proj.to_string_lossy().replace('\\', "/");
    let alt_s = alt_dir.to_string_lossy().replace('\\', "/");

    step("CU1b'''. `-e CURDIR=...` overrides the built-in default");
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            "up",
            &override_s,
            "-e",
            &format!("CURDIR={alt_s}"),
        ],
    )?;
    expect(
        out.contains("app[builtin-override-proj] registered"),
        &format!("the overridden declaration registers: {out:?}"),
    )?;
    let record = std::fs::read_to_string(apps.join("builtin-override-proj.toml"))?;
    let want_command = norm(&format!(
        "command = \"{}/sleep.sh\"",
        std::fs::canonicalize(&alt_dir)?.display()
    ));
    expect(
        norm(&record).contains(&want_command),
        &format!("the explicit -e value wins (want {want_command:?}): {record:?}"),
    )?;
    wait_running(ws, "ov_web")?;

    // -- identity declarations (add-program-user) ---------------------------

    step("CU1c. identity is resolved and judged before anything is written or started");
    let id_proj = ws.root.join("identity-proj");
    std::fs::create_dir_all(&id_proj)?;
    let id_s = id_proj.to_string_lossy().replace('\\', "/");
    let id_record = apps.join("identity-proj.toml");
    let decl_with = |extra: &str| {
        format!(
            "[program.id_web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\n\
             startsecs = 0.2\nrestart = \"always\"\n{extra}"
        )
    };
    // Parse-time failures (unknown account/group, malformed umask) are 400s
    // with zero side effects: no record, no placeholder, no process.
    for (tag, extra, want) in [
        (
            "an unknown user",
            "user = \"no-such-account-xyz\"\n",
            "does not exist",
        ),
        (
            "an unknown group",
            "group = \"no-such-group-xyz\"\n",
            "does not exist",
        ),
        ("a malformed umask", "umask = \"08\"\n", "umask"),
    ] {
        std::fs::write(id_proj.join(DECLARATION_FILE), decl_with(extra))?;
        let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &id_s])?;
        expect(
            !ok && code == 1,
            &format!("{tag} is a validation error (exit 1), got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains(want),
            &format!("{tag} names the cause: {combined:?}"),
        )?;
    }
    expect(
        !id_record.exists() && !apps.join("identity-proj.toml.pending").exists(),
        "identity refusals wrote no record and left no placeholder",
    )?;
    expect(
        pid_of(ws, "id_web")?.is_none(),
        "identity refusals started no process",
    )?;

    if current_uid_e2e() != 0 {
        // A non-root daemon can never switch users (design D3): refused at
        // preview/submit time, never entering the restart loop.
        std::fs::write(
            id_proj.join(DECLARATION_FILE),
            decl_with("user = \"nobody\"\n"),
        )?;
        let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &id_s])?;
        expect(
            !ok && code == 1,
            &format!("a non-root daemon refuses cross-user (exit 1), got {code}: {combined:?}"),
        )?;
        expect(
            combined.contains("cannot switch users"),
            &format!("the refusal explains why: {combined:?}"),
        )?;
        expect(
            !id_record.exists(),
            "the refused declaration wrote no record",
        )?;
    } else {
        // Root: drop to `nobody` and apply the umask, then read both back from
        // the child itself.
        let mask_file = ws.root.join("identity-umask.txt");
        let uid_file = ws.root.join("identity-uid.txt");
        std::fs::write(
            id_proj.join(DECLARATION_FILE),
            format!(
                "[program.id_web]\ncommand = \"sh\"\nargs = [\"-c\", \"umask > {m}; id -u > {u}; sleep 100000\"]\n\
                 startsecs = 0.2\nrestart = \"always\"\nuser = \"nobody\"\numask = \"0077\"\n",
                m = mask_file.display(),
                u = uid_file.display(),
            ),
        )?;
        let out = cli(bin, ws, &["compose", "up", &id_s])?;
        expect(
            out.contains("app[identity-proj] registered"),
            &format!("the drop declaration registers: {out:?}"),
        )?;
        wait_running(ws, "id_web")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(mask_file.is_file() && uid_file.is_file()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        expect(
            std::fs::read_to_string(&mask_file)?.trim() == "0077",
            "the child created files under the declared umask",
        )?;
        expect(
            std::fs::read_to_string(&uid_file)?.trim() == "65534",
            "the child runs as the declared user (nobody)",
        )?;
        cli(bin, ws, &["stop", "identity-proj", "id_web"])?;
    }

    step("CU2. identical re-run is a no-op with exit 0");
    let mtime_before = mtime_of(&record2);
    let web_pid = pid_of(ws, "p2_web")?;
    let out = cli(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        out.contains("unchanged"),
        &format!("the identical up reports unchanged: {out:?}"),
    )?;
    expect(
        mtime_of(&record2) == mtime_before,
        "the record was not rewritten",
    )?;
    expect(
        pid_of(ws, "p2_web")? == web_pid,
        "running programs were not touched",
    )?;

    step("CU3. identical: a user-stopped program stays stopped with a notice");
    // Mid-lifetime the daemon start rules keep a user-stopped program down no
    // matter its policy (start_eligible's in-memory flag rule), so `compose
    // up`'s ensure-running reports the skip instead of pulling it.
    cli(bin, ws, &["stop", "proj2", "p2_web"])?;
    wait_state_in(ws, "p2_web", &["stopped"])?;
    let out = cli(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        out.contains("unchanged") && out.contains("kept it stopped"),
        &format!("the skip notice names the user stop record: {out:?}"),
    )?;
    expect(
        mtime_of(&record2) == mtime_before,
        "the record was not rewritten",
    )?;
    expect(
        pid_of(ws, "p2_web")?.is_none(),
        "the stopped program stays stopped",
    )?;
    // An explicit start clears the record; the identical up is a no-op again.
    cli(bin, ws, &["start", "proj2", "p2_web"])?;
    wait_running(ws, "p2_web")?;
    let out = cli(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        out.contains("unchanged"),
        &format!("the identical up is a no-op again: {out:?}"),
    )?;
    expect(
        mtime_of(&record2) == mtime_before,
        "the record was not rewritten",
    )?;

    step(
        "CU3b. identical: a naturally-exited program is pulled up (the reachable ensure-running path)",
    );
    // The end-to-end shape of the ensure-running pull-up: an `on-failure`
    // program whose exit code is expected lands `exited` with no user stop
    // record — the same shape a daemon boot loads, so the identical up pulls
    // it exactly as a boot would, and the record stays untouched. (A
    // `stopped`-without-record program is boot-only state mid-lifetime: every
    // CLI stop writes the record.)
    let exit_proj = ws.root.join("exit-proj");
    std::fs::create_dir_all(&exit_proj)?;
    std::fs::write(
        exit_proj.join(DECLARATION_FILE),
        format!(
            "[program.of_web]\ncommand = \"{sleep_s}\"\nargs = [\"2\"]\nstartsecs = 0.2\nrestart = \"on-failure\"\n"
        ),
    )?;
    let exit_s = exit_proj.to_string_lossy().replace('\\', "/");
    let exit_record = apps.join("exit-proj.toml");
    let out = cli(bin, ws, &["compose", "up", &exit_s])?;
    expect(
        out.contains("app[exit-proj] registered"),
        &format!("the fresh on-failure declaration registers: {out:?}"),
    )?;
    wait_running(ws, "of_web")?;
    let exit_mtime = mtime_of(&exit_record);
    // exit 0 is on-failure's expected code: no restart, just `exited`.
    wait_state_in(ws, "of_web", &["exited"])?;
    expect(
        pid_of(ws, "of_web")?.is_none(),
        "the program is down on its own (no stop record involved)",
    )?;
    let out = cli(bin, ws, &["compose", "up", &exit_s])?;
    expect(
        out.contains("converged") && out.contains("started of_web"),
        &format!("the identical up pulled the exited program: {out:?}"),
    )?;
    expect(
        mtime_of(&exit_record) == exit_mtime,
        "ensure-running never rewrites the record",
    )?;
    wait_running(ws, "of_web")?;
    // The record branch of the same gates: with a user stop record the same
    // identical up keeps the program down with the notice.
    cli(bin, ws, &["stop", "exit-proj", "of_web"])?;
    wait_state_in(ws, "of_web", &["stopped"])?;
    let out = cli(bin, ws, &["compose", "up", &exit_s])?;
    expect(
        out.contains("unchanged") && out.contains("kept it stopped"),
        &format!("the user stop record branch keeps it stopped: {out:?}"),
    )?;
    expect(
        pid_of(ws, "of_web")?.is_none(),
        "the recorded program stays stopped",
    )?;
    expect(
        mtime_of(&exit_record) == exit_mtime,
        "the record was not rewritten",
    )?;

    step("CU4. the unless-stopped user stop record is kept, even across a daemon restart");
    cli(bin, ws, &["stop", "proj2", "p2_opt"])?;
    wait_state_in(ws, "p2_opt", &["stopped"])?;
    let out = cli(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        out.contains("unchanged") && out.contains("kept it stopped"),
        &format!("the skip notice names the user stop record: {out:?}"),
    )?;
    expect(
        out.contains("ak start proj2 p2_opt"),
        &format!("the notice carries the pull-up hint: {out:?}"),
    )?;
    expect(
        pid_of(ws, "p2_opt")?.is_none(),
        "the stopped program stays stopped",
    )?;
    expect(
        mtime_of(&record2) == mtime_before,
        "the record was not rewritten",
    )?;
    // The record lives in the durable state_dir: a fresh daemon honors it too
    // (harden-daemon-autostart), while the `always` program p2_web is pulled
    // by the boot regardless of its own record.
    shutdown_daemon(ws, daemon);
    *daemon = spawn_daemon(bin, ws)?;
    wait_running(ws, "p2_web")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_of(ws, "p2_opt")?.is_some() {
        if Instant::now() > deadline {
            bail!("the unless-stopped record did not survive the daemon restart");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let out = cli(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        out.contains("kept it stopped"),
        &format!("the fresh daemon's identical up keeps the record: {out:?}"),
    )?;

    if cfg!(unix) {
        step("CU5. TTY confirmation, no-branch: nothing changes, exit non-zero");
        write_compose_declaration(&proj2, "p2", &sleep_s, "0.25")?;
        let cmd = format!(
            "{} --config {} compose up {}",
            bin.display(),
            ws.config_arg(),
            proj2_s
        );
        let (ok, text) = run_pty(&cmd, b"n\n")?;
        expect(
            !ok,
            &format!("the declined confirmation exits non-zero: {text:?}"),
        )?;
        expect(
            text.contains("[y/N]"),
            &format!("the prompt was shown on the terminal: {text:?}"),
        )?;
        expect(
            text.contains("nothing was changed"),
            &format!("the decline reports zero changes: {text:?}"),
        )?;
        expect(
            mtime_of(&record2) == mtime_before,
            "the record was not rewritten",
        )?;
        expect(
            pid_of(ws, "p2_worker")?.is_some(),
            "the decline stopped nothing",
        )?;

        step("CU6. TTY confirmation, yes-branch: stop, rewrite, restart");
        let worker_pid = pid_of(ws, "p2_worker")?;
        let (ok, text) = run_pty(&cmd, b"y\n")?;
        expect(ok, &format!("the confirmed update exits 0: {text:?}"))?;
        expect(
            text.contains("app[proj2] registered"),
            &format!("the confirmed update reports the rewrite: {text:?}"),
        )?;
        let on_disk = std::fs::read_to_string(&record2)?;
        expect(
            on_disk.contains("0.25"),
            "the record was rewritten from the declaration",
        )?;
        let new_pid = wait_running(ws, "p2_worker")?;
        expect(
            Some(new_pid) != worker_pid,
            "the replaced program came back as a new process",
        )?;
        expect(
            pid_of(ws, "p2_opt")?.is_none(),
            "the user-stopped program is still not pulled up after the update",
        )?;
    } else {
        println!("    (windows: the TTY confirmation scenarios need a pty; skipping)");
    }

    step("CU7. non-TTY refusal is zero-side-effect; --force is the passthrough yes");
    write_compose_declaration(&proj2, "p2", &sleep_s, "0.3")?;
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &proj2_s])?;
    expect(
        !ok && code != 0,
        &format!("the non-interactive session refuses, got code {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("--force"),
        &format!("the refusal names the --force bypass: {combined:?}"),
    )?;
    let on_disk = std::fs::read_to_string(&record2)?;
    expect(
        on_disk.contains("0.25"),
        "the refusal did not rewrite the record",
    )?;
    expect(
        pid_of(ws, "p2_worker")?.is_some(),
        "the refusal stopped nothing",
    )?;
    let out = cli(bin, ws, &["compose", "up", &proj2_s, "--force"])?;
    expect(
        out.contains("app[proj2] registered"),
        &format!("--force behaves like the interactive yes: {out:?}"),
    )?;
    let on_disk = std::fs::read_to_string(&record2)?;
    expect(on_disk.contains("0.3"), "the forced rewrite landed")?;
    wait_running(ws, "p2_worker")?;

    step("CU8. an adhoc/ run record is adopted (adhoc record deleted, top-level lands)");
    cli(
        bin,
        ws,
        &["run", "--", &sleep_s, "100000", "--name", "taken"],
    )?;
    wait_running(ws, "taken")?;
    expect(
        apps.join("adhoc/taken.toml").is_file(),
        "the run product lives in adhoc/",
    )?;
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &take_s, "--name", "taken"])?;
    expect(
        !ok && code != 0,
        &format!("the takeover needs a confirmation (non-TTY refuses), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("--force"),
        "the refusal names the --force bypass",
    )?;
    expect(
        apps.join("adhoc/taken.toml").is_file(),
        "the refused takeover left the adhoc record alone",
    )?;
    let out = cli(
        bin,
        ws,
        &["compose", "up", &take_s, "--name", "taken", "--force"],
    )?;
    expect(
        out.contains("app[taken] registered"),
        &format!("the confirmed adoption reports the new record: {out:?}"),
    )?;
    expect(
        !apps.join("adhoc/taken.toml").exists(),
        "the adhoc record was deleted by the adoption",
    )?;
    expect(
        apps.join("taken.toml").is_file(),
        "the compose record is top-level",
    )?;
    wait_running(ws, "t_web")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_of(ws, "taken")?.is_some() {
        if Instant::now() > deadline {
            bail!("the adopted-away run process was never stopped");
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    step("CU9. an external deployment link is refused, --force included");
    let ext_dir = ws.root.join("ext-app");
    std::fs::create_dir_all(&ext_dir)?;
    std::fs::write(
        ext_dir.join(DECLARATION_FILE),
        format!(
            "[program.ext_web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nrestart = \"always\"\n"
        ),
    )?;
    link_registration(&ext_dir.join(DECLARATION_FILE), &apps.join("ext.toml"))?;
    let ext_before = mtime_of(&apps.join("ext.toml"));
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &proj2_s, "--name", "ext"])?;
    expect(
        !ok && code != 0,
        &format!("the external record is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("ak remove ext"),
        &format!("the refusal carries the remove guidance: {combined:?}"),
    )?;
    expect(!combined.contains("[y/N]"), "the refusal never prompts")?;
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["compose", "up", &proj2_s, "--name", "ext", "--force"],
    )?;
    expect(
        !ok && code != 0,
        &format!("--force does not lift the external refusal, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("ak remove ext"),
        "the forced refusal carries the guidance too",
    )?;
    expect(
        mtime_of(&apps.join("ext.toml")) == ext_before,
        "the external link was never touched",
    )?;

    step("CU10. a startup failure stops the round and leaves zero residue");
    let (ok, code, combined) = cli_try(bin, ws, &["compose", "up", &fail_s])?;
    expect(
        !ok && code != 0,
        &format!("the failed startup exits non-zero, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("f_bad"),
        &format!("the failure names the program: {combined:?}"),
    )?;
    expect(!apps.join("fail-proj.toml").exists(), "no record residue")?;
    let mut stray: Vec<String> = app_dir_files(ws)
        .into_iter()
        .filter(|f| f.ends_with(".toml.pending"))
        .collect();
    stray.extend(
        std::fs::read_dir(apps.join("adhoc"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|f| f.ends_with(".toml.pending"))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    expect(
        stray.is_empty(),
        &format!("no placeholder residue anywhere: {stray:?}"),
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_of(ws, "f_good")?.is_some() {
        if Instant::now() > deadline {
            bail!("the already-started program of the failed round was never stopped");
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    step("CU11. `ps --all` labels the registration origin (compose vs run)");
    cli(
        bin,
        ws,
        &["run", "--", &sleep_s, "100000", "--name", "remnant"],
    )?;
    wait_running(ws, "remnant")?;
    let out = cli(bin, ws, &["ps", "--all"])?;
    expect(
        out.contains("ORIGIN"),
        &format!("the origin column is on: {out:?}"),
    )?;
    let row = |name: &str, what: &str| -> Result<String> {
        out.lines()
            .find(|l| l.contains(name))
            .map(|l| l.to_string())
            .ok_or_else(|| anyhow::anyhow!("assertion failed: no ps row for {what}: {out}"))
    };
    expect(
        row("p0_web", "compose snapshot")?.ends_with("compose"),
        "the compose snapshot is labelled compose",
    )?;
    expect(
        row("p2_web", "second compose snapshot")?.ends_with("compose"),
        "the second compose snapshot is labelled compose",
    )?;
    expect(
        row("remnant", "adhoc record")?.ends_with("run"),
        "the adhoc/ record is labelled run",
    )?;
    expect(
        row("ext", "external link")?.ends_with("compose"),
        "the top-level link is labelled compose",
    )?;

    step("CU12. a pre-partition top-level run file keeps working, labelled compose");
    std::fs::write(
        apps.join("legacy.toml"),
        format!(
            "[app]\ndesc = \"pre-partition run file\"\n\n\
             [program.legacy]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nwork_dir = \"{}\"\nrestart = \"always\"\n",
            ws.root.display()
        ),
    )?;
    cli(bin, ws, &["config", "--reload"])?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match row_in(&cli(bin, ws, &["ps", "--all"])?, "legacy") {
            Some(l) if l.ends_with("compose") => {
                expect(
                    true,
                    "the legacy top-level file is listed with origin compose",
                )?;
                break;
            }
            _ => {
                if Instant::now() > deadline {
                    bail!("the legacy top-level run file never showed up labelled compose");
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    expect(
        !apps.join("adhoc/legacy.toml").exists(),
        "the legacy file was not migrated into adhoc/",
    )?;

    step("CU13. `run --force` refuses a top-level record (BREAKING)");
    let mtime_before = mtime_of(&record2);
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &[
            "run", "--force", "--", &sleep_s, "100000", "--name", "proj2",
        ],
    )?;
    expect(
        !ok && code != 0,
        &format!("run --force on a top-level record is refused, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("top level") && combined.contains("compose up"),
        &format!("the refusal points at remove / compose up: {combined:?}"),
    )?;
    expect(
        mtime_of(&record2) == mtime_before,
        "the record was not touched",
    )?;
    expect(
        pid_of(ws, "p2_web")?.is_some(),
        "the refused overwrite stopped nothing",
    )?;

    step("CU13b. removing an adhoc/ record deletes the file and reports its path");
    cli(
        bin,
        ws,
        &["run", "--", &sleep_s, "100000", "--name", "mortal"],
    )?;
    wait_running(ws, "mortal")?;
    expect(
        apps.join("adhoc/mortal.toml").is_file(),
        "the run record lives in adhoc/",
    )?;
    cli(bin, ws, &["stop", "mortal"])?;
    wait_state_in(ws, "mortal", &["stopped"])?;
    let out = cli(bin, ws, &["remove", "mortal"])?;
    expect(
        out.contains("generated config file removed")
            && out.contains("mortal.toml")
            && out.contains("adhoc"),
        &format!("the removal names the deleted adhoc record: {out:?}"),
    )?;
    expect(
        !apps.join("adhoc/mortal.toml").exists(),
        "the adhoc record file is gone",
    )?;
    expect(
        !apps.join("mortal.toml").exists(),
        "nothing landed at the top level",
    )?;
    expect(
        pid_of(ws, "mortal")?.is_none(),
        "the removed program left the projection",
    )?;

    step("CU14. the offline `ps --all` degradation keeps the origin labels");
    let _ = control_http(&ws.control_socket, "POST", "/v1/shutdown", None);
    let deadline = Instant::now() + Duration::from_secs(15);
    while socket_health_ok(&ws.control_socket) {
        if Instant::now() > deadline {
            bail!("the daemon did not shut down for the offline listing");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let (ok, code, out) = cli_try(bin, ws, &["ps", "--all"])?;
    expect(
        ok && code == 0,
        &format!("the offline listing exits 0, got {code}"),
    )?;
    expect(
        out.contains("daemon offline") && out.contains("ORIGIN"),
        &format!("the offline listing keeps the origin column: {out:?}"),
    )?;
    expect(
        out.lines()
            .any(|l| l.contains("remnant") && l.ends_with("run")),
        "the offline listing labels the adhoc record run",
    )?;
    expect(
        out.lines()
            .any(|l| l.contains("legacy") && l.ends_with("compose")),
        "the offline listing labels the top-level record compose",
    )?;
    Ok(())
}

/// The first table line containing `name`, if any.
fn row_in(table: &str, name: &str) -> Option<String> {
    table
        .lines()
        .find(|l| l.contains(name))
        .map(|l| l.to_string())
}

// -- harden-daemon-autostart: boot simulation / state_dir / systemd smoke ----

/// A per-pass isolated workspace: own socket, log_dir, EXPLICIT workspace
/// local `state_dir` (harden-daemon-autostart — the derived default would be
/// shared per-user and couple scenarios), a spare `logs2` for the log-dir
/// migration scenario, no webui, and one app (name `app_name`) from the given
/// TOML body.
fn setup_pass_workspace(tag: &str, app_name: &str, app_toml: &str) -> Result<Workspace> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs", "logs2", "state", "app-pass"] {
        std::fs::create_dir_all(root.join(d)).context("create pass workspace dirs")?;
    }
    std::fs::write(root.join("app-pass").join(DECLARATION_FILE), app_toml)?;
    link_registration(
        &root.join("app-pass").join(DECLARATION_FILE),
        &root.join(format!("apps/{app_name}.toml")),
    )?;
    let control_socket = control_socket_in(&root);
    write_pass_daemon_config(&root, &control_socket, "logs")?;
    Ok(Workspace {
        root,
        control_socket,
        webui_port: 0,
    })
}

/// The `[daemon]` block the pass workspaces run on: socket pinned into the
/// workspace, `log_dir` the named subdir, `state_dir` the workspace-local
/// `state/`. Rewritten between rounds (7.3 changes log_dir with the state
/// pinned).
fn write_pass_daemon_config(root: &Path, socket: &Path, log_subdir: &str) -> Result<()> {
    let log_dir = root.join(log_subdir).to_string_lossy().replace('\\', "/");
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.3\napp_dir = \"apps\"\n",
            socket = socket_toml_value(socket),
        ),
    )?;
    Ok(())
}

/// 7.2 模拟开机 (boot simulation): the SAME daemon config runs
/// `daemon start --foreground` rounds that mimic a reboot — programs are
/// pulled up per their restart policy, the unless-stopped user-stop record
/// persists across the restart, `managed_by` stays null (manual foreground
/// start is not service-managed) and `ak daemon shutdown` exits 0.
fn boot_sim_pass(bin: &Path) -> Result<()> {
    let ws = setup_pass_workspace(
        "bootsim",
        "sim",
        "[app]\n\n[program.sim-always]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\nrestart = \"always\"\n\n[program.sim-us]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\nrestart = \"unless-stopped\"\n\n[program.sim-no]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\nrestart = \"no\"\n",
    )?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = boot_sim_scenarios(bin, &ws, &mut daemon);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn boot_sim_scenarios(bin: &Path, ws: &Workspace, daemon: &mut Daemon) -> Result<()> {
    step("BS1. boot round 1: pull-up per restart policy; manual start is unmanaged");
    wait_running(ws, "sim-always")?;
    wait_running(ws, "sim-us")?;
    expect(
        pid_of(ws, "sim-no")?.is_none(),
        "restart = no is not pulled up at daemon boot",
    )?;
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    expect(
        v["daemon"]["managed_by"].is_null(),
        &format!(
            "foreground manual start projects managed_by = null, got {}",
            v["daemon"]["managed_by"]
        ),
    )?;

    step("BS2. user stop persists the record in state_dir (never log_dir)");
    cli(bin, ws, &["stop", "sim", "sim-us"])?;
    wait_state_in(ws, "sim-us", &["stopped"])?;
    let record = ws.root.join("state/state.json");
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    expect(
        text.contains("sim-us"),
        &format!("the user-stop record is persisted in state_dir: {text:?}"),
    )?;
    expect(
        !ws.root.join("logs/state.json").exists(),
        "no record is kept in log_dir",
    )?;

    step("BS3. `ak daemon shutdown` on a manual daemon exits 0");
    shutdown_and_wait(bin, ws)?;

    step("BS4. boot round 2 (same config): record keeps unless-stopped down");
    *daemon = spawn_daemon(bin, ws)?;
    wait_running(ws, "sim-always")?;
    expect(
        pid_of(ws, "sim-no")?.is_none(),
        "restart = no stays down across the restart",
    )?;
    expect(
        pid_of(ws, "sim-us")?.is_none(),
        "unless-stopped stays stopped across the reboot (record kept)",
    )?;
    let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    expect(
        v["daemon"]["managed_by"].is_null(),
        "the second manual boot is still unmanaged",
    )?;
    // An explicit start clears the record.
    cli(bin, ws, &["start", "sim", "sim-us"])?;
    wait_running(ws, "sim-us")?;
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    expect(
        !text.contains("sim-us"),
        &format!("an explicit start cleared the record: {text:?}"),
    )?;
    Ok(())
}

/// 7.3 state_dir isolation + one-time migration: a user stop lands in the
/// explicit state_dir, a log_dir change (round 2) cannot lose it, and a
/// legacy `<log_dir>/state.json` is migrated once (removed at the old spot,
/// an existing record at the target is never overwritten).
fn state_dir_pass(bin: &Path) -> Result<()> {
    let ws = setup_pass_workspace(
        "statedir",
        "sd",
        "[app]\n\n[program.sd-a]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\nrestart = \"unless-stopped\"\n\n[program.sd-b]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\nrestart = \"unless-stopped\"\n",
    )?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = state_dir_scenarios(bin, &ws, &mut daemon);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn state_dir_scenarios(bin: &Path, ws: &Workspace, daemon: &mut Daemon) -> Result<()> {
    let record = ws.root.join("state/state.json");
    step("SD1. explicit state_dir: the user stop lands there, not in log_dir");
    wait_running(ws, "sd-a")?;
    wait_running(ws, "sd-b")?;
    cli(bin, ws, &["stop", "sd", "sd-a"])?;
    wait_state_in(ws, "sd-a", &["stopped"])?;
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    expect(
        text.contains("sd-a"),
        &format!("the record is in the explicit state_dir: {text:?}"),
    )?;
    expect(
        !ws.root.join("logs/state.json").exists(),
        "log_dir holds no record",
    )?;
    shutdown_and_wait(bin, ws)?;

    step("SD2. changing log_dir cannot lose the record");
    write_pass_daemon_config(&ws.root, &ws.control_socket, "logs2")?;
    *daemon = spawn_daemon(bin, ws)?;
    expect(
        pid_of(ws, "sd-a")?.is_none(),
        "sd-a stays stopped after the log_dir change (record independent of log_dir)",
    )?;
    wait_running(ws, "sd-b")?;
    shutdown_and_wait(bin, ws)?;

    step("SD3. legacy <log_dir>/state.json is migrated once on boot");
    // Pre-upgrade shape: the record sits in the CURRENT log_dir and the state
    // dir has nothing yet.
    std::fs::remove_file(&record).ok();
    std::fs::write(
        ws.root.join("logs2/state.json"),
        "{\"user_stopped\": [\"sd-a\"]}",
    )?;
    *daemon = spawn_daemon(bin, ws)?;
    expect(
        !ws.root.join("logs2/state.json").exists(),
        "the legacy record was removed from the old location",
    )?;
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    expect(
        text.contains("sd-a"),
        &format!("the legacy record now lives in state_dir: {text:?}"),
    )?;
    expect(
        pid_of(ws, "sd-a")?.is_none(),
        "the migrated record keeps sd-a stopped",
    )?;
    wait_running(ws, "sd-b")?;
    shutdown_and_wait(bin, ws)?;

    step("SD4. an existing record at the target is never overwritten");
    std::fs::write(
        ws.root.join("logs2/state.json"),
        "{\"user_stopped\": [\"sd-a\", \"sd-b\"]}",
    )?;
    *daemon = spawn_daemon(bin, ws)?;
    expect(
        ws.root.join("logs2/state.json").exists(),
        "the legacy file stays in place when the target already has a record",
    )?;
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    expect(
        text.contains("sd-a") && !text.contains("sd-b"),
        &format!("the target record was not merged/overwritten: {text:?}"),
    )?;
    expect(
        pid_of(ws, "sd-a")?.is_none(),
        "sd-a still governed by the state_dir record",
    )?;
    wait_running(ws, "sd-b")?;
    Ok(())
}

/// One parsed `[section]` of a unit file: (name, key=value pairs in order).
#[cfg_attr(windows, allow(dead_code))] // only the gated unix smoke calls it
fn unit_sections(unit: &str) -> Vec<(&str, Vec<(&str, &str)>)> {
    let mut out: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
    for line in unit.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((name, Vec::new()));
            continue;
        }
        if let (Some(section), Some((k, v))) = (out.last_mut(), line.split_once('=')) {
            section.1.push((k.trim(), v.trim()));
        }
    }
    out
}

/// The value of `key` inside `section`, or `None` (wrong section = missing).
#[cfg_attr(windows, allow(dead_code))] // only the gated unix smoke calls it
fn unit_value<'a>(
    secs: &'a [(&str, Vec<(&'a str, &'a str)>)],
    section: &str,
    key: &str,
) -> Option<&'a str> {
    secs.iter()
        .find(|(n, _)| *n == section)
        .and_then(|(_, kvs)| kvs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v))
}

/// The SM2 unit assertions ride a root-gated smoke, so the section parser is
/// pinned here against a sample that mirrors `render_unit`'s output shape
/// (src/service.rs's own tests pin the renderer itself).
#[cfg(test)]
mod unit_assert_tests {
    use super::*;

    const SAMPLE_UNIT: &str = "\
[Unit]
Description=appkeeper process keeper
Wants=network-online.target
After=network.target network-online.target
StartLimitIntervalSec=60
StartLimitBurst=5

[Service]
ExecStart=/usr/local/bin/ak daemon start --foreground --config /etc/appkeeper/daemon.toml
Restart=always
RestartSec=3
KillSignal=SIGTERM
KillMode=mixed
TimeoutStopSec=16
Environment=PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RuntimeDirectory=appkeeper/0
RuntimeDirectoryMode=0700
StateDirectory=appkeeper/0
StateDirectoryMode=0750

[Install]
WantedBy=multi-user.target
";

    #[test]
    fn unit_sections_expose_keys_per_section() {
        let secs = unit_sections(SAMPLE_UNIT);
        assert_eq!(
            unit_value(&secs, "Unit", "After"),
            Some("network.target network-online.target")
        );
        assert_eq!(
            unit_value(&secs, "Unit", "StartLimitIntervalSec"),
            Some("60")
        );
        assert_eq!(unit_value(&secs, "Unit", "StartLimitBurst"), Some("5"));
        assert_eq!(unit_value(&secs, "Service", "KillMode"), Some("mixed"));
        assert_eq!(
            unit_value(&secs, "Service", "RuntimeDirectory"),
            // The per-uid layer carries the LITERAL uid of the service
            // account (root smoke install = 0): `%U` would always expand to
            // 0 in a system unit regardless of User= (systemd.unit(5)).
            Some("appkeeper/0")
        );
        assert_eq!(
            unit_value(&secs, "Service", "StateDirectory"),
            Some("appkeeper/0")
        );
        assert_eq!(
            unit_value(&secs, "Service", "Environment"),
            Some("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        );
        assert_eq!(
            unit_value(&secs, "Install", "WantedBy"),
            Some("multi-user.target")
        );
        // Keys do not leak across sections.
        assert_eq!(unit_value(&secs, "Service", "StartLimitBurst"), None);
        assert_eq!(unit_value(&secs, "Unit", "KillMode"), None);
    }

    #[test]
    fn unit_sections_keep_section_order() {
        let (iu, is, ii) = (
            SAMPLE_UNIT.find("[Unit]"),
            SAMPLE_UNIT.find("[Service]"),
            SAMPLE_UNIT.find("[Install]"),
        );
        assert!(matches!((iu, is, ii), (Some(a), Some(b), Some(c)) if a < b && b < c));
    }
}

/// The last journal lines of one unit — failure diagnostics for the smoke.
#[cfg(unix)]
fn systemd_unit_journal(unit: &str) -> String {
    Command::new("journalctl")
        .args(["-u", unit, "-n", "40", "--no-pager"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// 7.4 real-systemd smoke + 7.1 unit content assertions. Gated: runs ONLY
/// with `AK_E2E_SYSTEMD=1` as root on a booted systemd host (it registers a
/// real, uniquely named unit and boots the daemon as a system service);
/// every other environment prints skip and continues.
fn systemd_smoke_pass(bin: &Path) -> Result<()> {
    let gated = std::env::var("AK_E2E_SYSTEMD").ok().as_deref() == Some("1");
    if !cfg!(unix) || current_uid_e2e() != 0 || !gated {
        println!(
            "    skip: the systemd smoke needs AK_E2E_SYSTEMD=1 and root \
             (installs a real unit and boots it)"
        );
        return Ok(());
    }
    if !Path::new("/run/systemd/system").is_dir() {
        println!("    skip: no running systemd manager (/run/systemd/system is missing)");
        return Ok(());
    }
    let root = std::env::temp_dir().join(format!("ak-xtask-systemd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let result = systemd_smoke_body(bin, &root);
    // Scrub guard (mirrors the Windows service pass): no ak-e2e-smoke unit may
    // survive a failed run.
    let unit = format!("ak-e2e-smoke-{}.service", std::process::id());
    let _ = Command::new("systemctl").args(["stop", &unit]).output();
    let _ = Command::new("systemctl").args(["disable", &unit]).output();
    let _ = std::fs::remove_file(Path::new("/etc/systemd/system").join(&unit));
    let _ = Command::new("systemctl").arg("daemon-reload").output();
    let _ = std::fs::remove_dir_all(&root);
    result
}

#[cfg(unix)]
fn systemd_smoke_body(bin: &Path, root: &Path) -> Result<()> {
    for d in ["apps", "logs", "state", "app-smoke"] {
        std::fs::create_dir_all(root.join(d))?;
    }
    let socket = root.join("ak.sock");
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {:?}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.3\napp_dir = \"apps\"\n",
            socket.to_string_lossy(),
        ),
    )?;
    let sleep = find_sleep()?;
    std::fs::write(
        root.join("app-smoke").join(DECLARATION_FILE),
        format!(
            "[app]\n\n[program.smoke]\ncommand = {:?}\nstartsecs = 0.2\nrestart = \"always\"\n",
            sleep.to_string_lossy()
        ),
    )?;
    link_registration(
        &root.join("app-smoke").join(DECLARATION_FILE),
        &root.join("apps/smoke.toml"),
    )?;
    let ws = Workspace {
        root: root.to_path_buf(),
        control_socket: socket,
        webui_port: 0,
    };
    let unit_name = format!("ak-e2e-smoke-{}", std::process::id());
    let unit_path = Path::new("/etc/systemd/system").join(format!("{unit_name}.service"));

    step("SM1. real systemd: `install --start` registers and boots the service");
    cli(
        bin,
        &ws,
        &[
            "daemon",
            "install",
            "--unit-file",
            unit_path.to_str().unwrap(),
            "--start",
        ],
    )?;

    step("SM2. unit content: hardening keys land in the right sections");
    let unit_text = std::fs::read_to_string(&unit_path)?;
    let secs = unit_sections(&unit_text);
    // [Unit]: boot ordering + start-rate limit.
    expect(
        unit_value(&secs, "Unit", "Wants") == Some("network-online.target"),
        &format!(
            "Wants=network-online.target in [Unit]: {:?}",
            unit_value(&secs, "Unit", "Wants")
        ),
    )?;
    expect(
        unit_value(&secs, "Unit", "After") == Some("network.target network-online.target"),
        &format!(
            "After=network.target network-online.target in [Unit]: {:?}",
            unit_value(&secs, "Unit", "After")
        ),
    )?;
    expect(
        unit_value(&secs, "Unit", "StartLimitIntervalSec") == Some("60"),
        &format!(
            "StartLimitIntervalSec=60 in [Unit]: {:?}",
            unit_value(&secs, "Unit", "StartLimitIntervalSec")
        ),
    )?;
    expect(
        unit_value(&secs, "Unit", "StartLimitBurst") == Some("5"),
        &format!(
            "StartLimitBurst=5 in [Unit]: {:?}",
            unit_value(&secs, "Unit", "StartLimitBurst")
        ),
    )?;
    // [Service]: the hardened stop/restart/runtime/state set.
    let exec = unit_value(&secs, "Service", "ExecStart").unwrap_or_default();
    expect(
        exec.contains("daemon start --foreground --config"),
        &format!("ExecStart is the foreground entry: {exec:?}"),
    )?;
    expect(
        unit_value(&secs, "Service", "Restart") == Some("always"),
        &format!(
            "Restart=always (default policy): {:?}",
            unit_value(&secs, "Service", "Restart")
        ),
    )?;
    expect(
        unit_value(&secs, "Service", "KillMode") == Some("mixed"),
        &format!(
            "KillMode=mixed: {:?}",
            unit_value(&secs, "Service", "KillMode")
        ),
    )?;
    expect(
        // The smoke installs as root without --user, so the literal uid is 0
        // (`%U` would expand to 0 anyway — but NOT because of User=; the
        // literal keeps non-root installs pointing at their own uid layer).
        unit_value(&secs, "Service", "RuntimeDirectory") == Some("appkeeper/0"),
        &format!(
            "RuntimeDirectory=appkeeper/0: {:?}",
            unit_value(&secs, "Service", "RuntimeDirectory")
        ),
    )?;
    expect(
        unit_value(&secs, "Service", "RuntimeDirectoryMode") == Some("0700"),
        &format!(
            "RuntimeDirectoryMode=0700: {:?}",
            unit_value(&secs, "Service", "RuntimeDirectoryMode")
        ),
    )?;
    expect(
        unit_value(&secs, "Service", "StateDirectory") == Some("appkeeper/0"),
        &format!(
            "StateDirectory=appkeeper/0: {:?}",
            unit_value(&secs, "Service", "StateDirectory")
        ),
    )?;
    expect(
        unit_value(&secs, "Service", "StateDirectoryMode") == Some("0750"),
        &format!(
            "StateDirectoryMode=0750: {:?}",
            unit_value(&secs, "Service", "StateDirectoryMode")
        ),
    )?;
    expect(
        unit_value(&secs, "Service", "Environment")
            == Some("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        &format!(
            "Environment=PATH=… is pinned: {:?}",
            unit_value(&secs, "Service", "Environment")
        ),
    )?;
    // The stop budget derives from the slowest stop_timeout (2×3.0s + 10s).
    let tts = unit_value(&secs, "Service", "TimeoutStopSec")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    expect(
        tts >= 16,
        &format!("TimeoutStopSec >= 2*stop_timeout+10: {tts}"),
    )?;
    expect(
        !unit_text.contains("KillMode=control-group")
            && !unit_text.contains("ProtectSystem")
            && !unit_text.contains("RuntimeDirectory=appkeeper\n"),
        "no shared-root runtime dir, no control-group kill, no sandbox directives",
    )?;
    expect(
        unit_value(&secs, "Install", "WantedBy") == Some("multi-user.target"),
        &format!(
            "WantedBy=multi-user.target in [Install]: {:?}",
            unit_value(&secs, "Install", "WantedBy")
        ),
    )?;
    let (iu, is, ii) = (
        unit_text.find("[Unit]"),
        unit_text.find("[Service]"),
        unit_text.find("[Install]"),
    );
    expect(
        matches!((iu, is, ii), (Some(a), Some(b), Some(c)) if a < b && b < c),
        &format!("section order [Unit] < [Service] < [Install]: {iu:?} {is:?} {ii:?}"),
    )?;

    step("SM3. service-managed daemon: managed_by=systemd, shutdown refused");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if socket_health_ok(&ws.control_socket) {
            break;
        }
        if Instant::now() > deadline {
            bail!(
                "the systemd-smoke daemon never became healthy: {}",
                systemd_unit_journal(&unit_name)
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    wait_running(&ws, "smoke")?;
    let pid = pid_of(&ws, "smoke")?.context("the smoke program has a pid")?;
    let v: serde_json::Value = serde_json::from_str(&api(&ws, "/v1/status")?)?;
    expect(
        v["daemon"]["managed_by"] == "systemd",
        &format!(
            "managed_by projects systemd under the unit, got {}",
            v["daemon"]["managed_by"]
        ),
    )?;
    let (code, body) = control_http(&ws.control_socket, "POST", "/v1/shutdown", None)?;
    expect(
        code == 409,
        &format!("shutdown of a systemd-managed daemon is 409, got {code}: {body}"),
    )?;
    expect(
        body.contains("systemctl stop") && body.contains(&unit_name),
        &format!("the 409 names `systemctl stop <unit>`: {body}"),
    )?;
    expect(
        pid_of(&ws, "smoke")? == Some(pid),
        "the refused shutdown stopped nothing",
    )?;

    step("SM4. systemctl stop: graceful, no leftover children");
    let out = Command::new("systemctl")
        .args(["stop", &format!("{unit_name}.service")])
        .output()
        .context("systemctl stop")?;
    expect(out.status.success(), "systemctl stop succeeded")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if !socket_health_ok(&ws.control_socket) {
            break;
        }
        if Instant::now() > deadline {
            bail!(
                "the daemon did not exit after systemctl stop: {}",
                systemd_unit_journal(&unit_name)
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // KillMode=mixed + the daemon's own graceful stop: the child must be gone.
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) {
        if Instant::now() > deadline {
            bail!("leftover child process {pid} after systemctl stop");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let active = Command::new("systemctl")
        .args(["is-active", &format!("{unit_name}.service")])
        .output()
        .context("systemctl is-active")?;
    expect(
        !active.status.success(),
        "the unit is inactive after the stop",
    )?;
    // The unit's StateDirectory (/var/lib/appkeeper/0 for the root unit) must
    // survive both the stop and the uninstall below.
    expect(
        Path::new("/var/lib/appkeeper/0").is_dir(),
        "the unit's StateDirectory survives the stop",
    )?;

    step("SM5. uninstall removes the unit, keeps the state");
    cli(
        bin,
        &ws,
        &[
            "daemon",
            "uninstall",
            "--unit-file",
            unit_path.to_str().unwrap(),
        ],
    )?;
    expect(!unit_path.exists(), "the unit file is gone")?;
    let enabled = Command::new("systemctl")
        .args(["is-enabled", &format!("{unit_name}.service")])
        .output()
        .context("systemctl is-enabled")?;
    expect(!enabled.status.success(), "the unit is no longer enabled")?;
    expect(
        Path::new("/var/lib/appkeeper/0").is_dir(),
        "uninstall did not delete the StateDirectory",
    )?;
    Ok(())
}

/// Non-unix hosts never reach the systemd smoke (the gate above already
/// skips); this arm only keeps the call site cfg-free.
#[cfg(not(unix))]
fn systemd_smoke_body(_bin: &Path, _root: &Path) -> Result<()> {
    bail!("the systemd smoke is unix-only")
}

/// Ask the daemon to shut down and wait for the endpoint to go quiet.
fn shutdown_and_wait(bin: &Path, ws: &Workspace) -> Result<()> {
    cli(bin, ws, &["daemon", "shutdown"])?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if !socket_health_ok(&ws.control_socket) {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("daemon did not shut down within 15s");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// `daemon start` (background) in its own isolated workspace: cold start
/// becomes ready, prints the address + log path, and a second start is
/// refused as a bind conflict (non-zero, names the live instance) without
/// starting a second process.
fn detach_pass(bin: &Path) -> Result<()> {
    step("R9. `daemon start` cold start + second instance is refused as already-running");
    let root = std::env::temp_dir().join(format!("ak-xtask-detach-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("logs"))?;
    let endpoint = control_socket_in(&root);
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nlog_level = \"warn\"\n",
            socket = socket_toml_value(&endpoint),
        ),
    )?;
    let cfg = root.join("daemon.toml");
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["daemon", "start"])?;
    expect(ok, &format!("daemon start exits 0, got {code}: {combined}"))?;
    expect(
        combined.contains(endpoint.display().to_string().as_str()),
        &format!("the ready message prints the control endpoint: {combined:?}"),
    )?;
    expect(
        combined.contains("daemon.out.log"),
        &format!("the ready message prints the background log path: {combined:?}"),
    )?;
    expect(
        root.join("logs/daemon.out.log").is_file(),
        "the background log file exists",
    )?;
    // A second background start is a bind conflict: background-daemon spec
    //「端口已占用时报错」— non-zero exit, the message names the live instance,
    // and no second process is started.
    let (ok, code, combined) = cli_try_cfg(bin, &cfg, &["daemon", "start"])?;
    expect(
        !ok && code != 0,
        &format!("a second daemon start fails on the live instance, got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("already running"),
        &format!("it reports the already-running daemon: {combined:?}"),
    )?;
    expect(
        combined.contains(endpoint.display().to_string().as_str()),
        &format!("the conflict message names the endpoint: {combined:?}"),
    )?;
    // The first instance is untouched by the refused start.
    let (ok, code, c) = cli_try_cfg(bin, &cfg, &["ps"])?;
    expect(
        ok,
        &format!("the live daemon still answers ps (code {code}): {c:?}"),
    )?;
    // Shut the background daemon down through the control plane.
    let (ok, code, c) = cli_try_cfg(bin, &cfg, &["daemon", "shutdown"])?;
    expect(
        ok,
        &format!("the background daemon shuts down via the CLI (code {code}): {c:?}"),
    )?;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

// -- unix stop-signal pass (handle-daemon-quit-signal) -----------------------

/// The daemon under a signal scenario: either a foreground child this harness
/// spawned (`daemon start --foreground`) or a background daemon found by pid
/// (the `daemon start` re-exec chain).
struct SignalCase {
    daemon: SignalDaemon,
    /// Pids of the app programs taken before the signal; asserted dead at the
    /// end (belt and braces next to the guard's process sweep).
    app_pids: Vec<u32>,
    /// The scenario workspace: the fallback sweep in `Drop` finds leftover
    /// script processes by their unique argv under this root.
    root: PathBuf,
}

enum SignalDaemon {
    Child(Child),
    /// A pid we do not own a `Child` for (the background re-exec form).
    Pid(u32),
}

impl SignalCase {
    fn daemon_pid(&self) -> u32 {
        match self.daemon {
            SignalDaemon::Child(ref c) => c.id(),
            SignalDaemon::Pid(pid) => pid,
        }
    }

    /// Has the daemon exited, and did it complete gracefully? The owned-child
    /// form reports the real status; the background-pid form cannot observe
    /// its exit status (not its parent), so it reports `Some(Exited)` as soon
    /// as the pid is gone and the graceful completion is asserted through the
    /// daemon log instead.
    fn daemon_exit_status(&mut self) -> Option<std::process::ExitStatus> {
        match self.daemon {
            SignalDaemon::Child(ref mut c) => c.try_wait().ok().flatten(),
            SignalDaemon::Pid(pid) => {
                if pid_alive(pid) {
                    return None;
                }
                #[cfg(unix)]
                {
                    Some(std::os::unix::process::ExitStatusExt::from_raw(0))
                }
                #[cfg(not(unix))]
                {
                    unreachable!("only used by the unix signal pass")
                }
            }
        }
    }

    fn daemon_alive(&mut self) -> bool {
        match self.daemon {
            SignalDaemon::Child(ref mut c) => matches!(c.try_wait(), Ok(None)),
            SignalDaemon::Pid(pid) => pid_alive(pid),
        }
    }
}

impl Drop for SignalCase {
    fn drop(&mut self) {
        // Best-effort cleanup on every path (assertion failures included):
        // the daemon first, then every app it may have left behind.
        let pid = self.daemon_pid();
        kill_pid(pid);
        for app in &self.app_pids {
            kill_pid(*app);
        }
        // The app scripts run in their own process groups, so a SIGKILLed
        // daemon leaves them behind. Sweep them by their unique argv (the
        // workspace path), independent of the pids captured above.
        #[cfg(unix)]
        {
            let app_dir = self.root.join("app-stop");
            for name in ["boot", "quick", "stubborn"] {
                let script = app_dir.join(format!("{name}.sh"));
                for pid in pids_with_arg(&script.display().to_string()) {
                    kill_pid(pid);
                }
            }
        }
        if let SignalDaemon::Child(ref mut c) = self.daemon {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// SIGKILL one pid through `/bin/kill`, ignoring "no such process".
#[cfg(unix)]
fn kill_pid(pid: u32) {
    let _ = Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn kill_pid(_pid: u32) {}

/// Is the pid still alive (`kill -0` succeeds)?
#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn pid_alive(_pid: u32) -> bool {
    false
}

/// Send one Unix signal (by name: `TERM`, `QUIT`) to a pid — never to a
/// process group (design D4).
#[cfg(unix)]
fn signal_pid(pid: u32, sig: &str) -> Result<()> {
    let status = Command::new("kill")
        .arg(format!("-{sig}"))
        .arg(pid.to_string())
        .status()
        .context("run kill(1)")?;
    if !status.success() {
        bail!("failed to send SIG{sig} to pid {pid}: {status}");
    }
    Ok(())
}

#[cfg(not(unix))]
fn signal_pid(_pid: u32, _sig: &str) -> Result<()> {
    bail!("unix signals are not available on this platform")
}

/// The stop-marker app used by the signal scenarios. Every program records
/// its name into `stops.txt` at the moment its TERM trap runs (so the file's
/// line order is the observed stop order), except `stubborn`, which ignores
/// TERM and can only be stopped by the `stop_timeout` hard kill — it records
/// `stubborn-term` when it receives the (ignored) TERM, which also proves the
/// daemon reached it. `stop_timeout` is 1s for `stubborn`, small enough to
/// keep the suite fast yet long enough to observe the daemon still waiting.
///
/// The bodies live in small shell scripts instead of inline `args` strings:
/// the trap command itself contains single quotes, which TOML's literal
/// strings cannot carry.
#[cfg(unix)]
fn write_signal_apps(root: &Path) -> Result<()> {
    let stops = root.join("stops.txt");
    let app_dir = root.join("app-stop");
    std::fs::create_dir_all(&app_dir)?;
    let mut text = String::from("[app]\nrestart = 'always'\n\n");
    // Start order is name-sorted within the app (boot, quick, stubborn), which
    // is also the shutdown iteration order of the existing `shutdown_all`.
    let mut add = |name: &str, trap_body: &str, stop_timeout: f64| -> Result<()> {
        let script = app_dir.join(format!("{name}.sh"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n{trap_body}\nwhile :; do sleep 0.05; done\n",
                trap_body = trap_body
            ),
        )?;
        chmod_exec(&script)?;
        text.push_str(&format!(
            "[program.{name}]\ncommand = '/bin/sh'\nargs = ['{script}']\n\
             startsecs = 0.2\nstop_timeout = {stop_timeout}\n\n",
            script = script.display()
        ));
        Ok(())
    };
    add(
        "boot",
        &format!("trap 'echo boot >> {f}; exit 0' TERM", f = stops.display()),
        5.0,
    )?;
    add(
        "quick",
        &format!("trap 'echo quick >> {f}; exit 0' TERM", f = stops.display()),
        5.0,
    )?;
    add(
        "stubborn",
        &format!("trap 'echo stubborn-term >> {f}' TERM", f = stops.display()),
        1.0,
    )?;
    let file = app_dir.join(DECLARATION_FILE);
    std::fs::write(&file, text)?;
    link_registration(&file, &root.join("apps/stop.toml"))?;
    Ok(())
}

/// Isolated workspace for the stop-signal scenarios: no webui, a private
/// control endpoint and log dir.
#[cfg(unix)]
fn setup_signal_workspace(tag: &str) -> Result<Workspace> {
    let root = std::env::temp_dir().join(format!("ak-xtask-signal-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs", "app-stop"] {
        std::fs::create_dir_all(root.join(d)).context("create signal dirs")?;
    }
    let control_socket = control_socket_in(&root);
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nlog_level = \"info\"\nmonitor_interval = 0.2\napp_dir = \"apps\"\n",
            socket = socket_toml_value(&control_socket),
        ),
    )?;
    write_signal_apps(&root)?;
    Ok(Workspace {
        root,
        control_socket,
        webui_port: 0,
    })
}

/// The line order of the stop marker (names only).
#[cfg(unix)]
fn stop_order(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("stops.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// pid of the background daemon: the process whose argv carries this
/// workspace's config path and the `start --foreground` re-exec form.
#[cfg(unix)]
fn find_daemon_pid(ws: &Workspace) -> Result<u32> {
    let cfg = ws.root.join("daemon.toml").display().to_string();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for pid in pids_with_arg(&cfg) {
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
                continue;
            };
            let argv: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
            if argv.iter().any(|a| *a == b"--foreground") {
                return Ok(pid);
            }
        }
        if Instant::now() > deadline {
            bail!(
                "could not find the background daemon for {}",
                ws.root.display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The daemon's own stdout/stderr: `daemon.out.log` at the workspace root for
/// the foreground form this harness spawns, and under `logs/` for the
/// background re-exec.
#[cfg(unix)]
fn daemon_log_text(ws: &Workspace) -> String {
    for p in [
        ws.root.join("daemon.out.log"),
        ws.root.join("logs/daemon.out.log"),
    ] {
        if let Ok(t) = std::fs::read_to_string(p) {
            return t;
        }
    }
    String::new()
}

/// One real-signal scenario: start the daemon, wait for all programs, send
/// `sig` to the daemon pid, then assert the graceful contract.
#[cfg(unix)]
fn signal_scenario(bin: &Path, tag: &str, sig: &str, background: bool) -> Result<()> {
    let label = format!("SIG{sig}");
    let label = label.as_str();
    let ws = setup_signal_workspace(tag)?;
    let result = (|| -> Result<()> {
        // The background form re-execs `ak daemon start --foreground -c
        // <config>`, so it exercises the same chain systemd and the SCM use.
        let daemon = if background {
            let (ok, code, out) =
                cli_try_cfg(bin, &ws.root.join("daemon.toml"), &["daemon", "start"])?;
            if !ok {
                bail!("background `daemon start` failed ({code}): {out}");
            }
            SignalDaemon::Pid(find_daemon_pid(&ws)?)
        } else {
            SignalDaemon::Child(spawn_daemon(bin, &ws)?.child)
        };
        let mut case = SignalCase {
            daemon,
            app_pids: Vec::new(),
            root: ws.root.clone(),
        };
        // All three programs must be running before the signal is sent.
        for program in ["boot", "quick", "stubborn"] {
            let pid = wait_running(&ws, program)?;
            case.app_pids.push(pid);
        }
        let before = stop_order(&ws.root);
        expect(
            before.is_empty(),
            &format!("{label}: no stop marker before the signal: {before:?}"),
        )?;

        let t0 = Instant::now();
        signal_pid(case.daemon_pid(), sig)?;

        // The stubborn app ignores TERM and gets a 1s grace window: during it
        // the daemon must still be alive, waiting, and the app must still run.
        std::thread::sleep(Duration::from_millis(300));
        let stubborn_pid = case.app_pids[2];
        expect(
            case.daemon_alive(),
            &format!("{label}: the daemon is still alive while its apps stop"),
        )?;
        expect(
            pid_alive(stubborn_pid),
            &format!("{label}: the daemon waits for the stubborn app ({stubborn_pid})"),
        )?;
        expect(
            stop_order(&ws.root) == ["boot", "quick", "stubborn-term"],
            &format!(
                "{label}: the graceful apps stopped first, the stubborn one is still holding: {:?}",
                stop_order(&ws.root)
            ),
        )?;

        // A repeated delivery during the graceful stop must not shorten it or
        // restart the teardown (design D3): the same stop signal once more and
        // the other stop signal once.
        let other = if sig == "TERM" { "QUIT" } else { "TERM" };
        signal_pid(case.daemon_pid(), sig)?;
        signal_pid(case.daemon_pid(), other)?;

        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = case.daemon_exit_status() {
                break status;
            }
            if Instant::now() > deadline {
                bail!("{label}: the daemon did not exit within 30s of the signal");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let elapsed = t0.elapsed();
        expect(
            status.success(),
            &format!("{label}: the daemon exited successfully ({status}) after {elapsed:?}"),
        )?;
        // The notifier saw the signal and the supervisor finished the whole
        // shutdown (the log proof also covers the background form, whose exit
        // status is not observable).
        let log = daemon_log_text(&ws);
        expect(
            log.matches("shutdown signal received").count() >= 1,
            &format!("{label}: the signal notifier ran: {log}"),
        )?;
        // Idempotency, observed rather than assumed: the repeated deliveries
        // above must not re-enter the shutdown. `shutdown_all` announces itself
        // once per call, so exactly one occurrence proves it ran once.
        let shutdown_calls = log.matches("shutdown: stopping 3 program(s)").count();
        expect(
            shutdown_calls == 1,
            &format!(
                "{label}: the existing shutdown_all ran exactly once (saw {shutdown_calls}): {log}"
            ),
        )?;
        let requested = log
            .matches("shutdown requested, stopping all programs")
            .count();
        expect(
            requested == 1,
            &format!("{label}: the supervisor left its loop once (saw {requested}): {log}"),
        )?;
        expect(
            log.contains("all programs stopped, appkeeper exits"),
            &format!("{label}: the daemon exited only after every program stopped: {log}"),
        )?;
        // No app survives the daemon (the hard kill plus `wait` reaped it).
        for (i, pid) in case.app_pids.iter().enumerate() {
            expect(
                !pid_alive(*pid),
                &format!("{label}: app #{} ({pid}) is gone", i),
            )?;
        }
        expect(
            stop_order(&ws.root) == ["boot", "quick", "stubborn-term"],
            &format!(
                "{label}: the stop order is unchanged by repeated signals: {:?}",
                stop_order(&ws.root)
            ),
        )?;
        // The 1s `stop_timeout` of the stubborn app ran before the daemon
        // exited: a repeated signal neither skipped nor shortened it.
        expect(
            elapsed >= Duration::from_millis(800),
            &format!("{label}: the stubborn app's stop_timeout was honoured ({elapsed:?})"),
        )?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

/// Unix stop-signal acceptance (handle-daemon-quit-signal tasks 2.1/2.2):
/// SIGTERM, SIGQUIT and (the unchanged Ctrl+C path) SIGINT all drive the
/// graceful shutdown through the same notifier, app processes are reaped
/// before the daemon exits, the `stop_timeout` hard kill happens first, and
/// repeated signals are idempotent. Windows has no POSIX signals: the SCM
/// stop path is covered by `windows_service_pass`.
fn stop_signal_pass(bin: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        step("S1. SIGTERM: apps are reaped by the existing shutdown path; the daemon exits last");
        signal_scenario(bin, "term", "TERM", false)?;
        step("S2. SIGQUIT through the background re-exec chain follows the same graceful stop");
        signal_scenario(bin, "quit", "QUIT", true)?;
        // SIGINT is the interactive Ctrl+C contract the change must preserve
        // (background-daemon「前台语义不变」): it now rides the same notifier
        // instead of `ctrlc`, so it needs the same evidence.
        step("S3. SIGINT (Ctrl+C) keeps the foreground daemon on the graceful stop path");
        signal_scenario(bin, "int", "INT", false)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = bin;
        println!("    (skipped on windows: no POSIX signals; SCM stop is covered by the M pass)");
        Ok(())
    }
}

// -- actions scenario group (actions + glossary change) ----------------------

/// Write the scenario app used by the actions pass: one long-running service
/// with a custom-action toolbox, a USR1/USR2-trapping program and a plain
/// sleeper, chained by dependencies so the fan-out order is observable.
/// The `appkeeper` binary path and daemon config path are baked into the
/// chained-restart action (the CLI reads connection info from the config).
fn setup_actions_app(ws: &Workspace, bin: &Path) -> Result<()> {
    let dir = ws.root.join("acts");
    std::fs::create_dir_all(&dir)?;
    let bin_s = bin.display().to_string().replace('\\', "/");
    let cfg_s = ws.config_arg().replace('\\', "/");
    // Command separator: sh takes `;`, cmd takes `&`.
    let seq = if cfg!(windows) { "& " } else { "; " };
    let chained = format!(
        "echo old_svc_pid=${{program.svc.pid}}{seq}{bin} --config {cfg} restart acts svc{seq}{bin} --config {cfg} pid svc",
        bin = bin_s,
        cfg = cfg_s,
        seq = seq,
    );
    let text = format!(
        r#"[app]
restart = "no"

[program.svc]
command = "sleep 100000"
startsecs = 0.2

[program.svc.action.ping]
command = "echo svc_pid=${{program.svc.pid}} svc_state=${{program.svc.state}}"
timeout = 10

[program.svc.action.workdir_probe]
command = "{workdir_probe}"
timeout = 5

[program.svc.action.slow]
command = "sleep 31"
timeout = 2

[program.svc.action.ring]
command = "sleep 4"
timeout = 30

[program.svc.action.chained]
command = "{chained}"
timeout = 60

[program.svc.action.stopped_pid]
command = "echo stopped_svc_pid=[${{program.svc.pid}}]"
timeout = 10

[program.svc.action.multiline]
command = '''
echo ml-one
echo ml-two
'''
timeout = 10

[program.svc.action.fail3]
command = "exit 3"
timeout = 10

[program.signalee]
command = "sleep 100000"
startsecs = 0.2
restart = "no"
depends_on = ["svc"]

[program.trapper]
command = "sh"
args = ["-c", "trap '' USR1 USR2; sleep 100000"]
startsecs = 0.2
restart = "no"
depends_on = ["signalee"]

[program.logger]
command = "sh"
args = ["-c", "while true; do echo tick; sleep 0.2; done"]
startsecs = 0.2
restart = "no"
"#,
        chained = chained,
        // MSYS `pwd` would print the /tmp POSIX form; cmd's builtin `cd`
        // prints the native Windows cwd.
        workdir_probe = if cfg!(windows) { "cd" } else { "pwd" },
    );
    std::fs::write(dir.join(DECLARATION_FILE), text)?;
    link_registration(&dir.join(DECLARATION_FILE), &ws.root.join("apps/acts.toml"))?;
    Ok(())
}

/// Offline (daemon not running): declarations validate, bad ones are refused
/// with actionable errors — charset (breaking tighten), unknown action
/// variable, built-in reserved word, timeout range.
fn actions_offline_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("H0. action declarations pass validate");
    let acts_file = ws.root.join("acts").join(DECLARATION_FILE);
    let out = cli(bin, ws, &["validate", &acts_file.to_string_lossy()])?;
    expect(
        out.contains("OK") && out.contains("program(s)"),
        "the acts config with 7 declared actions validates",
    )?;

    step("H1. illegal identifier names are refused (dots, spaces, non-ASCII)");
    let bad_dir = ws.root.join("badcase");
    std::fs::create_dir_all(&bad_dir)?;
    let bad_file = bad_dir.join(DECLARATION_FILE);
    std::fs::write(&bad_file, "[program.\"my.web\"]\ncommand = 'sleep 1'\n")?;
    let (ok, code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(!ok, "a dotted program name fails validate")?;
    expect(code == 1, &format!("validate failure exits 1, got {code}"))?;
    expect(
        combined.contains("[A-Za-z0-9_-]"),
        "the error states the identifier charset",
    )?;
    std::fs::write(&bad_file, "[program.\"my web\"]\ncommand = 'sleep 1'\n")?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(
        !ok && combined.contains("[A-Za-z0-9_-]"),
        "a spaced program name is refused",
    )?;
    let (ok, _code, combined) = cli_try(
        bin,
        ws,
        &["compose", &acts_file.to_string_lossy(), "--name", "my.app"],
    )?;
    expect(
        !ok && combined.contains("[A-Za-z0-9_-]"),
        "`compose --name my.app` is refused (dots are not identifiers)",
    )?;
    let (ok, _code, combined) = cli_try(
        bin,
        ws,
        &[
            "compose",
            &acts_file.to_string_lossy(),
            "--name",
            "bad name",
        ],
    )?;
    expect(
        !ok && combined.contains("[A-Za-z0-9_-]"),
        "`compose --name \"bad name\"` is refused (spaces are not identifiers)",
    )?;

    step("H2. unknown action variables are refused at validate time");
    std::fs::write(
        &bad_file,
        "[program.ok]\ncommand = 'sleep 1'\n\n[program.ok.action.bad]\ncommand = 'curl http://h/?x=${program.ok.hello}'\n",
    )?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(!ok, "an unknown variable field fails validate")?;
    expect(
        combined.contains("unknown action variable") && combined.contains("program.ok.hello"),
        "the error names the offending variable",
    )?;

    step("H3. built-in action names are reserved");
    std::fs::write(
        &bad_file,
        "[program.ok]\ncommand = 'sleep 1'\n\n[program.ok.action.stop]\ncommand = 'echo nope'\n",
    )?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(
        !ok && combined.contains("reserved"),
        "action `stop` is refused as reserved",
    )?;
    // Observe-only command names are NOT reserved (glossary 动作词表边界).
    std::fs::write(
        &bad_file,
        "[program.ok]\ncommand = 'sleep 1'\n\n[program.ok.action.status]\ncommand = 'echo hi'\n",
    )?;
    let out = cli(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(
        out.contains("OK"),
        "a custom action named `status` is allowed",
    )?;

    step("H4. action timeout must be > 0");
    std::fs::write(
        &bad_file,
        "[program.ok]\ncommand = 'sleep 1'\n\n[program.ok.action.t0]\ncommand = 'x'\ntimeout = 0\n",
    )?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(
        !ok && combined.contains("timeout"),
        "timeout = 0 is refused",
    )?;
    std::fs::write(
        &bad_file,
        "[program.ok]\ncommand = 'sleep 1'\n\n[program.ok.action.tn]\ncommand = 'x'\ntimeout = -1\n",
    )?;
    let (ok, _code, combined) = cli_try(bin, ws, &["validate", &bad_file.to_string_lossy()])?;
    expect(
        !ok && combined.contains("timeout"),
        "a negative timeout is refused",
    )?;
    Ok(())
}

/// Process-tree helper: pids whose argv contains exactly `arg` (unix only;
/// windows runs no tree assertions).
#[cfg(unix)]
fn pids_with_arg(arg: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for e in entries.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cmdline) = std::fs::read(e.path().join("cmdline")) else {
            continue;
        };
        if cmdline.split(|&b| b == 0).any(|a| a == arg.as_bytes()) {
            out.push(name.parse().unwrap());
        }
    }
    out
}

#[cfg(not(unix))]
fn pids_with_arg(_arg: &str) -> Vec<u32> {
    Vec::new()
}

/// Mark a helper script executable; a no-op where POSIX modes don't exist so
/// the $EDITOR/$VISUAL steps stay compiled (and skipped) on Windows.
#[cfg(unix)]
fn chmod_exec(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn chmod_exec(_p: &Path) -> std::io::Result<()> {
    Ok(())
}

fn state_of(ws: &Workspace, program: &str) -> Result<String> {
    let (_code, body) = socket_get(&ws.control_socket, &format!("/v1/programs/{program}"))?;
    let v: serde_json::Value = serde_json::from_str(&body)?;
    Ok(v.get("state")
        .and_then(|s| s.as_str())
        .unwrap_or("unknown")
        .to_string())
}

fn wait_state(ws: &Workspace, program: &str, want: &str) -> Result<()> {
    wait_state_in(ws, program, &[want])
}

fn wait_state_in(ws: &Workspace, program: &str, want: &[&str]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let have = state_of(ws, program)?;
        if want.contains(&have.as_str()) {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("{program} never reached {want:?} (state {have})");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Online actions pass: fan-out, custom-action contract, signal.
fn actions_online_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    // Everything below addresses the acts app; make sure the daemon loaded it.
    let svc_running = pid_of(ws, "svc")?;
    expect(
        svc_running.is_none(),
        "acts programs are not started (restart = no)",
    )?;

    step("H5. `start acts/all` fans out in dependency order");
    let out = cli(bin, ws, &["start", "acts/all"])?;
    // run-daemon-first re-renders the `start <app>` fan-out as one
    // `{program}  config=...  pid=...  status (...)` line per program; the
    // dependency order is asserted on the program name at each line start.
    let pos = |p: &str| out.find(&format!("{p}  config="));
    let (psvc, psig, ptrap) = (pos("svc"), pos("signalee"), pos("trapper"));
    expect(
        matches!((psvc, psig, ptrap), (Some(a), Some(b), Some(c)) if a < b && b < c),
        &format!("fan-out start lists svc < signalee < trapper: {out:?}"),
    )?;
    for name in ["svc", "signalee", "trapper"] {
        wait_running(ws, name)?;
    }

    if cfg!(unix) {
        step("H5b. `ak log -f` streams new lines and stays alive (unix)");
        // logger (started by the fan-out above) echoes `tick` every 0.2s.
        let follow_path = ws.root.join("follow.out");
        let follow = std::fs::File::create(&follow_path)?;
        let mut child = Command::new(bin)
            .arg("--config")
            .arg(ws.config_arg())
            .args(["log", "logger", "--tail", "1", "-f"])
            .stdout(Stdio::from(follow))
            .stderr(Stdio::null())
            .spawn()
            .context("spawn `log -f`")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let len1: usize;
        loop {
            let text = std::fs::read_to_string(&follow_path).unwrap_or_default();
            if text.contains("tick") {
                len1 = text.len();
                break;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("log follow never showed a tick line");
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        // The stream must keep growing after the initial tail (following,
        // not a one-shot tail), and the client must still be running.
        std::thread::sleep(Duration::from_millis(1500));
        let len2 = std::fs::read_to_string(&follow_path)?.len();
        expect(
            len2 > len1,
            &format!("new lines kept arriving after the tail ({len1} -> {len2} bytes)"),
        )?;
        expect(
            matches!(child.try_wait(), Ok(None)),
            "`log -f` is still following (no self-exit)",
        )?;
        let _ = child.kill();
        let _ = child.wait()?;
    }

    step("H5c. control-plane API: status JSON, 409 transition, 404 unknown targets");
    let (code, body) = api_checked(ws, "GET", "/v1/status", "")?;
    expect(
        code == 200,
        &format!("GET /v1/status answers 200, got {code}"),
    )?;
    expect(
        body.contains("\"daemon\"")
            && body.contains("\"programs\"")
            && body.contains("\"unhealthy\"")
            && body.contains("\"pid\""),
        "status JSON carries daemon info and per-program pid/unhealthy",
    )?;
    let (code, body) = api_checked(ws, "POST", "/v1/programs/svc/start", "{}")?;
    expect(
        code == 409,
        &format!("starting a running program is 409, got {code}"),
    )?;
    expect(
        body.contains("already"),
        "the 409 explains the invalid transition",
    )?;
    let (code, _) = api_checked(ws, "GET", "/v1/programs/ghost", "")?;
    expect(code == 404, &format!("unknown program is 404, got {code}"))?;
    let (code, body) = api_checked(ws, "POST", "/v1/programs/ghost/start", "{}")?;
    expect(
        code == 404,
        &format!("starting an unknown program is 404, got {code}"),
    )?;
    expect(
        body.contains("unknown program"),
        "the 404 names the unknown program",
    )?;
    let (code, _) = api_checked(ws, "POST", "/v1/programs/svc/actions/nosuch", "{}")?;
    expect(code == 404, &format!("unknown action is 404, got {code}"))?;
    let (code, _) = api_checked(ws, "POST", "/v1/apps/ghost/start", "{}")?;
    expect(
        code == 404,
        &format!("unknown app fan-out is 404, got {code}"),
    )?;
    // The CLI surfaces the same answers with exit code 1.
    let (ok, code, combined) = cli_try(bin, ws, &["action", "svc", "nosuch"])?;
    expect(
        !ok && code == 1,
        &format!("unknown action exits 1, got {code}"),
    )?;
    expect(combined.contains("404"), "the CLI error reports the 404")?;
    let (ok, code, combined) = cli_try(bin, ws, &["start", "ghost"])?;
    expect(
        !ok && code == 1,
        &format!("unknown app fan-out exits 1, got {code}"),
    )?;
    expect(
        combined.contains("unknown app") || combined.contains("404"),
        "the CLI error names the unknown app",
    )?;

    step("H6. custom action runs with variable substitution");
    wait_state(ws, "svc", "running")?;
    let svc_pid = pid_of(ws, "svc")?.expect("svc has a pid");
    let out = cli(bin, ws, &["action", "svc", "ping"])?;
    expect(
        out.contains(&format!("svc_pid={svc_pid}")),
        &format!("${{program.svc.pid}} substituted with the real pid: {out:?}"),
    )?;
    expect(
        out.contains("svc_state=running"),
        "state variable resolves to running",
    )?;

    step("H6b. a multi-line command runs as one shell script");
    let out = cli(bin, ws, &["action", "svc", "multiline"])?;
    expect(
        out.contains("ml-one") && out.contains("ml-two"),
        &format!("both lines of the multi-line command executed: {out:?}"),
    )?;

    step("H6c. `appkeeper action` passes the action's own exit code through");
    let (ok, code, combined) = cli_try(bin, ws, &["action", "svc", "fail3"])?;
    expect(
        !ok && code == 3,
        &format!("an exit-3 action exits 3, got {code}"),
    )?;
    expect(
        combined.contains("exited with code 3"),
        "the failure explains the action's exit code",
    )?;

    step("H7. the action cwd is the program's work_dir");
    let out = cli(bin, ws, &["action", "svc", "workdir_probe"])?;
    // The default work_dir is the directory of the app's RESOLVED deployment
    // file. A symlink registration resolves to the source dir; the hard-link
    // fallback (unprivileged Windows) is indistinguishable from its target,
    // so resolution lands on the link's own directory — either way the
    // invariant under test is "cwd == the app file the daemon loaded".
    let app_file = std::fs::canonicalize(ws.root.join("apps/acts.toml"))?;
    let expected = app_file.parent().unwrap();
    let got = std::fs::canonicalize(out.trim())?;
    expect(
        got == std::fs::canonicalize(expected)?,
        &format!("pwd == work_dir ({}): {out:?}", expected.display()),
    )?;

    step("H8. timeout kills the action process tree");
    let t0 = Instant::now();
    let (ok, code, combined) = cli_try(bin, ws, &["action", "svc", "slow"])?;
    let elapsed = t0.elapsed();
    expect(!ok, "a timed-out action fails the call")?;
    expect(code == 1, &format!("timeout exits 1, got {code}"))?;
    expect(
        combined.contains("timed out"),
        "the error says the action timed out",
    )?;
    expect(
        elapsed < Duration::from_secs(20),
        &format!("returned near the 2s timeout, took {elapsed:?} (sleep 31 was killed)"),
    )?;
    expect(
        pid_of(ws, "svc")? == Some(svc_pid),
        "the supervised program is unaffected by the action timeout",
    )?;
    #[cfg(unix)]
    {
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && !pids_with_arg("31").is_empty() {
            std::thread::sleep(Duration::from_millis(100));
        }
        expect(
            pids_with_arg("31").is_empty(),
            "no `sleep 31` survives the tree kill (/proc scan)",
        )?;
    }

    step("H9. same (program, action) is mutually exclusive, no queueing");
    // Fire the first ring call in the background (sleep 4, timeout 30),
    // then race a second one in: it must hit the 409, not queue.
    let handle = std::thread::spawn({
        let bin = bin.to_path_buf();
        let cfg = ws.config_arg();
        move || {
            let out = Command::new(&bin)
                .arg("--config")
                .arg(&cfg)
                .args(["action", "svc", "ring"])
                .output()
                .expect("run first ring");
            (
                out.status.success(),
                out.status.code().unwrap_or(-1),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
            )
        }
    });
    std::thread::sleep(Duration::from_millis(700));
    let (ok2, code2, combined2) = cli_try(bin, ws, &["action", "svc", "ring"])?;
    expect(!ok2, "the concurrent second call is refused")?;
    expect(
        code2 == 1,
        &format!("conflict exits 1, got {code2}: {combined2:?}"),
    )?;
    expect(
        combined2.contains("409") || combined2.contains("already running"),
        "the error says the action is already running",
    )?;
    let (ok1, code1, _) = handle.join().unwrap();
    expect(
        ok1 && code1 == 0,
        "the first ring call completed normally (exit 0)",
    )?;
    expect(
        pid_of(ws, "svc")? == Some(svc_pid),
        "mutual exclusion left the program untouched",
    )?;

    step("H10. an action can chain `ak restart` via the control plane");
    let out = cli(bin, ws, &["action", "svc", "chained"])?;
    expect(
        out.contains(&format!("old_svc_pid={svc_pid}")),
        "the substitution saw the pre-restart pid",
    )?;
    let new_pid = wait_running(ws, "svc")?;
    expect(
        new_pid != svc_pid,
        "the chained restart replaced the process",
    )?;
    expect(
        out.contains(&new_pid.to_string()),
        &format!("the action observed the new pid ({new_pid}): {out:?}"),
    )?;

    step("H11. actions run for stopped programs; pid substitutes to empty");
    cli(bin, ws, &["stop", "acts", "svc"])?;
    wait_state(ws, "svc", "stopped")?;
    let out = cli(bin, ws, &["action", "svc", "stopped_pid"])?;
    expect(
        out.contains("stopped_svc_pid=[]"),
        &format!("the pid of a stopped program is an empty string: {out:?}"),
    )?;

    if cfg!(unix) {
        step("H12. signal: whitelist in/out, case-insensitive, not-running (unix)");
        // USR2 lowercase: accepted, normalized; the trapper ignores USR1/USR2,
        // so its state machine must stay running with the same pid.
        let trap_pid = wait_running(ws, "trapper")?;
        let out = cli(bin, ws, &["signal", "trapper", "usr2"])?;
        expect(out.contains("delivered"), "lowercase usr2 is accepted")?;
        expect(
            pid_of(ws, "trapper")? == Some(trap_pid),
            "the trapped process survived USR2",
        )?;
        expect(
            state_of(ws, "trapper")? == "running",
            "signal did not change the state machine",
        )?;
        let out = cli(bin, ws, &["signal", "trapper", "USR1"])?;
        expect(out.contains("delivered"), "USR1 delivered to the trapper")?;
        expect(
            state_of(ws, "trapper")? == "running",
            "trapper still running after USR1",
        )?;
        // KILL is off-whitelist; the error points at stop.
        let (ok, code, combined) = cli_try(bin, ws, &["signal", "trapper", "KILL"])?;
        expect(!ok && code == 1, "KILL exits 1")?;
        expect(
            combined.contains("whitelist") && combined.contains("stop"),
            "the error explains the whitelist and the stop alternative",
        )?;
        expect(
            pid_of(ws, "trapper")? == Some(trap_pid),
            "the rejected signal did not touch the program",
        )?;
        // TERM really terminates (signalee has restart = "no").
        let out = cli(bin, ws, &["signal", "signalee", "TERM"])?;
        expect(out.contains("delivered"), "TERM delivered")?;
        wait_state(ws, "signalee", "exited")?;
        // No live child anymore: signaling must fail.
        let (ok, code, combined) = cli_try(bin, ws, &["signal", "signalee", "USR1"])?;
        expect(!ok && code == 1, "signaling an exited program exits 1")?;
        expect(
            combined.contains("not running"),
            "the error says there is no child to signal",
        )?;
    } else {
        println!("    (windows: signal scenarios require unix; skipping)");
    }

    step("H13. `stop acts/all` runs in reverse order");
    let out = cli(bin, ws, &["stop", "acts/all"])?;
    let (ptrap, psig, psvc) = (
        out.find("  trapper:"),
        out.find("  signalee:"),
        out.find("  svc:"),
    );
    expect(
        matches!((ptrap, psig, psvc), (Some(a), Some(b), Some(c)) if a < b && b < c),
        &format!("fan-out stop lists trapper < signalee < svc (reverse): {out:?}"),
    )?;
    // signalee was TERM-signaled to exit in H12 (restart = no): a
    // terminal state (exited) is as stopped as stopped itself — fan-out stop
    // must simply not leave anything running.
    for name in ["svc", "signalee", "trapper"] {
        wait_state_in(ws, name, &["stopped", "exited"])?;
    }

    step("H14. fan-out start covers user_stopped programs (issued from the shell)");
    // Every acts program is user-stopped at this point (explicit stop above
    // and in H11); the fan-out start must pull all of them up and clear the
    // marker. Issued via the shell to prove the shell verb fans out too.
    let out = cli(bin, ws, &["shell", "-e", "start acts/all"])?;
    expect(
        matches!((out.find("  svc:"), out.find("  signalee:"), out.find("  trapper:")),
            (Some(a), Some(b), Some(c)) if a < b && b < c),
        "fan-out start again lists all three in dependency order",
    )?;
    for name in ["svc", "signalee", "trapper"] {
        wait_running(ws, name)?;
        expect(
            matches!(state_of(ws, name)?.as_str(), "running" | "starting"),
            &format!("user-stopped {name} was started by the fan-out (marker cleared)"),
        )?;
    }

    step("H15. shell: ps table, unknown-command tolerance, restart, action exit code");
    // ps table: program name is the primary column, app is attribution; the
    // shared renderer adds the PENDING column (refine-cli-verbs).
    let out = cli(bin, ws, &["shell", "-e", "ps"])?;
    expect(
        [
            "NAME",
            "APP",
            "STATE",
            "PID",
            "RESTARTS",
            "UNHEALTHY",
            "PENDING",
        ]
        .iter()
        .all(|h| out.contains(h)),
        &format!("shell ps prints the aligned table header: {out:?}"),
    )?;
    expect(
        out.contains("svc") && out.contains("acts"),
        "rows name the program with its app as a separate column",
    )?;

    // REPL: an unknown command is reported (with a did-you-mean hint) and the
    // shell keeps reading — piped stdin drives the non-TTY fallback path.
    let svc_pid2 = wait_running(ws, "svc")?;
    let mut repl = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .arg("shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn shell repl")?;
    {
        use std::io::Write;
        repl.stdin
            .as_mut()
            .expect("stdin piped")
            .write_all(b"sttaus\npid svc\nexit\n")?;
    }
    let repl_out = repl.wait_with_output()?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&repl_out.stdout),
        String::from_utf8_lossy(&repl_out.stderr)
    );
    expect(
        repl_out.status.success(),
        "the shell leaves via `exit` with code 0",
    )?;
    expect(
        combined.contains("unknown command"),
        "the typo is reported as an unknown command",
    )?;
    expect(
        combined.contains("ps"),
        "the did-you-mean hint suggests the new `ps` word",
    )?;
    expect(
        combined.contains(&svc_pid2.to_string()),
        "the shell kept reading after the typo (`pid svc` answered)",
    )?;

    // restart through the shell hits the same control plane (same migration).
    let old_pid = wait_running(ws, "svc")?;
    let out = cli(bin, ws, &["shell", "-e", "restart acts svc"])?;
    expect(
        out.contains("svc"),
        &format!("shell restart reports the program: {out:?}"),
    )?;
    let new_pid = wait_running(ws, "svc")?;
    expect(
        new_pid != old_pid,
        "shell restart replaced the process like the CLI does",
    )?;

    // shell -e passes the action's own exit code through (like `appkeeper action`).
    let (ok, code, combined) = cli_try(bin, ws, &["shell", "-e", "action svc fail3"])?;
    expect(
        !ok && code == 3,
        &format!("shell action exit-3 → exit 3, got {code}"),
    )?;
    expect(
        combined.contains("exited with code 3"),
        "the shell explains the action's failure",
    )?;
    Ok(())
}

// -- webui lifecycle pass ---------------------------------------------------------

/// `GET /api/health` probe via curl (same mechanism as the daemon wait).
fn http_ok(url: &str) -> bool {
    Command::new("curl")
        .args(["-sf", "-m", "3", url])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// `GET /v1/webui` over the workspace control socket: the only surface that
/// carries the auto-mode console token (add-webui-launch-command D2).
fn webui_status(ws: &Workspace) -> Result<serde_json::Value> {
    let (code, body) = control_http(&ws.control_socket, "GET", "/v1/webui", None)?;
    if code != 200 {
        bail!("GET /v1/webui -> {code}: {body}");
    }
    serde_json::from_str(&body).with_context(|| format!("the /v1/webui payload parses: {body}"))
}

/// The console's browser-facing bootstrap URL plus its token (auto mode), as
/// reported by `GET /v1/webui`. Fixed-token consoles return no token, so the
/// URL carries no `?token=` (the credential gate handles the rest).
fn webui_launch_target(ws: &Workspace) -> Result<(String, Option<String>)> {
    let status = webui_status(ws)?;
    let base = status["url"]
        .as_str()
        .context("the /v1/webui status carries a url")?;
    let token = status
        .get("token")
        .and_then(|t| t.as_str())
        .map(str::to_string);
    let launch = match &token {
        Some(token) => format!("{base}/?token={token}"),
        None => format!("{base}/"),
    };
    Ok((launch, token))
}

/// Exchange the console's auto token for a session cookie, so console API
/// calls made by the harness travel the same path a browser does (the
/// workspace enables `[webui]` without `auth_token`, which is auto mode since
/// add-webui-launch-command: no unauthenticated console exists).
fn webui_cookie(ws: &Workspace) -> Result<String> {
    let token = webui_status(ws)?
        .get("token")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .context("the e2e workspace console runs in auto mode and reports a token")?;
    // `NUL` on Windows, `/dev/null` elsewhere: only the dumped headers matter.
    let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new("curl")
        .args(["-s", "-D", "-", "-o", sink, "-m", "10", "-X", "POST", "-H"])
        .arg(format!("X-Auth-Token: {token}"))
        .arg(format!("http://127.0.0.1:{}/api/auth", ws.webui_port))
        .output()
        .context("curl the console auth endpoint")?;
    let headers = String::from_utf8_lossy(&out.stdout).to_string();
    for line in headers.lines() {
        if line.len() >= 11 && line[..11].eq_ignore_ascii_case("set-cookie:") {
            let cookie = &line[11..];
            let pair = cookie.split(';').next().unwrap_or("").trim();
            if let Some(id) = pair.strip_prefix("ak_console=") {
                return Ok(id.to_string());
            }
        }
    }
    bail!("no ak_console session cookie in the /api/auth response: {headers}");
}

/// One console API call against the workspace's `[webui] listen`; returns the
/// status code and body. The console runs in auto mode (no configured
/// `auth_token`), so a session cookie is exchanged first — an unauthenticated
/// call would only ever answer 401 after this change.
fn web_http(ws: &Workspace, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String)> {
    let cookie = webui_cookie(ws)?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-s",
        "-m",
        "10",
        "-o",
        "-",
        "-w",
        "\n%{http_code}",
        "-X",
        method,
        "-H",
    ])
    .arg(format!("Cookie: ak_console={cookie}"));
    if let Some(b) = body {
        cmd.args(["-H", "content-type: application/json", "-d", b]);
    }
    cmd.arg(format!("http://127.0.0.1:{}{path}", ws.webui_port));
    let out = cmd.output().context("curl the console API")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (resp, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    Ok((code.trim().parse().unwrap_or(0), resp.to_string()))
}

/// Console `GET`; a non-2xx status is an error.
fn web_get(ws: &Workspace, path: &str) -> Result<String> {
    let (code, body) = web_http(ws, "GET", path, None)?;
    if !(200..300).contains(&code) {
        bail!("GET {path} -> {code}: {body}");
    }
    Ok(body)
}

/// The console is config-driven: `config --delete webui` + `reload` turns it
/// off, `config --set webui.listen=...` + `reload` turns it on or rebinds it
/// (config-driven-webui acceptance scenarios). Restores the setup listen so
/// the browser pass finds the console on `ws.webui_port`.
fn webui_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    let health = |port: u16| http_ok(&format!("http://127.0.0.1:{port}/api/health"));

    step("W0. an online write without --reload points at `ak config --reload`");
    // configuration spec (在线写后提示重载入口): the probe reads the control
    // endpoint from the pre-modification config, so the daemon is found and the
    // hint names the migrated entry point. The value written here (warn) is
    // already in effect; the hint prints for any successful write.
    let out = cli(bin, ws, &["config", "--set", "log_level=warn"])?;
    expect(
        out.contains("daemon is online") && out.contains("ak config --reload"),
        &format!("the online write names the reload entry point: {out:?}"),
    )?;

    step("W1. config --delete webui --reload stops the console (one-step write+reload)");
    expect(
        health(ws.webui_port),
        "the console answers before the test (setup wrote [webui])",
    )?;
    let out = cli(bin, ws, &["config", "--delete", "webui", "--reload"])?;
    expect(
        out.contains("deleted webui"),
        &format!("delete reports the removed table: {out:?}"),
    )?;
    expect(
        out.contains("webui: webui console disabled"),
        &format!("the attached reload reports the disabled console: {out:?}"),
    )?;
    expect(
        !out.contains("run `ak config --reload`"),
        &format!("an attached reload prints no reload hint: {out:?}"),
    )?;
    expect(
        !health(ws.webui_port),
        "the console port refuses connections after the reload",
    )?;

    step("W1b. `ak webui` on a disabled console exits 1 with the enable command");
    // control-plane spec (控制台未启用): a reachable daemon with no `[webui]`
    // section is exit 1 — not 3 and never a browser launch.
    let (ok, code, stdout, stderr) = cli_try_env(bin, ws, &["webui"], &[])?;
    let combined = format!("{stdout}{stderr}");
    expect(
        !ok && code == 1,
        &format!("`ak webui` without [webui] exits 1, got {code}: {combined:?}"),
    )?;
    expect(
        stdout.is_empty(),
        &format!("the disabled console prints no URL on stdout: {stdout:?}"),
    )?;
    expect(
        combined.contains("not enabled"),
        &format!("the error says the console is not enabled: {combined:?}"),
    )?;
    expect(
        combined.contains("ak config --set webui.listen=")
            && combined.contains("ak config --reload"),
        &format!("the error carries the enable + reload commands: {combined:?}"),
    )?;

    step("W2. config --set webui.listen + reload serves on the new address (off→on)");
    let new_port = free_port()?;
    let out = cli(
        bin,
        ws,
        &[
            "config",
            "--set",
            &format!("webui.listen=127.0.0.1:{new_port}"),
        ],
    )?;
    expect(
        out.contains("webui.listen"),
        &format!("set reports the written key: {out:?}"),
    )?;
    let out = cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains(&format!(
            "webui: webui console serving on http://127.0.0.1:{new_port}"
        )),
        &format!("reload reports the serving console: {out:?}"),
    )?;
    expect(health(new_port), "the console answers on the new port")?;
    expect(!health(ws.webui_port), "the old port stays closed")?;

    step("W2b. config --set + --reload in one command takes effect immediately");
    // configuration spec (写动作与 --reload 一步生效): the local write succeeds
    // and the reload follows in the same invocation; the "run `ak config
    // --reload`" hint is suppressed because it is already attached.
    let one_step_port = free_port()?;
    let out = cli(
        bin,
        ws,
        &[
            "config",
            "--set",
            &format!("webui.listen=127.0.0.1:{one_step_port}"),
            "--reload",
        ],
    )?;
    expect(
        out.contains(&format!("set webui.listen = 127.0.0.1:{one_step_port}")),
        &format!("the write is reported: {out:?}"),
    )?;
    expect(
        out.contains(&format!(
            "webui: webui console serving on http://127.0.0.1:{one_step_port}"
        )),
        &format!("the attached reload applied the console immediately: {out:?}"),
    )?;
    expect(
        !out.contains("run `ak config --reload`"),
        &format!("an attached reload prints no reload hint: {out:?}"),
    )?;
    expect(
        health(one_step_port),
        "the console serves on the new address right after the one-step command",
    )?;
    expect(!health(new_port), "the previous port is released")?;

    step("W3. restoring the listen + reload rebinds back (listen change)");
    let out = cli(
        bin,
        ws,
        &[
            "config",
            "--set",
            &format!("webui.listen=127.0.0.1:{}", ws.webui_port),
        ],
    )?;
    expect(
        out.contains("webui.listen"),
        &format!("set reports the restored key: {out:?}"),
    )?;
    let out = cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains(&format!("serving on http://127.0.0.1:{}", ws.webui_port)),
        &format!("reload reports the restored address: {out:?}"),
    )?;
    expect(
        health(ws.webui_port),
        "the original console port answers again",
    )?;
    expect(!health(new_port), "the temporary port is released")?;

    step("W4. reload with an occupied port degrades: note in the output, daemon keeps running");
    let blocker = std::net::TcpListener::bind("127.0.0.1:0")?;
    let occupied = blocker.local_addr()?.port();
    let _out = cli(
        bin,
        ws,
        &[
            "config",
            "--set",
            &format!("webui.listen=127.0.0.1:{occupied}"),
        ],
    )?;
    let out = cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains("webui: webui console unavailable"),
        &format!("reload reports the degraded console: {out:?}"),
    )?;
    expect(
        api(ws, "/v1/status")?.contains("programs"),
        "the daemon keeps serving the control plane",
    )?;
    // A degraded console (enabled but not serving) is exit 1 too, and the
    // error points at the address/occupancy fix (control-plane spec).
    let (ok, code, stdout, stderr) = cli_try_env(bin, ws, &["webui", "--print-url"], &[])?;
    let combined = format!("{stdout}{stderr}");
    expect(
        !ok && code == 1,
        &format!("`ak webui` on a degraded console exits 1, got {code}: {combined:?}"),
    )?;
    expect(
        stdout.is_empty(),
        &format!("the degraded console prints no URL on stdout: {stdout:?}"),
    )?;
    expect(
        combined.contains("not serving") && combined.contains("already in use"),
        &format!("the degraded-console error names the fix: {combined:?}"),
    )?;

    step("W5. freeing the port + reload recovers the console on the same address");
    drop(blocker);
    std::thread::sleep(Duration::from_millis(150));
    let out = cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains(&format!(
            "webui: webui console serving on http://127.0.0.1:{occupied}"
        )),
        &format!("reload recovers the console: {out:?}"),
    )?;
    expect(health(occupied), "the console answers after recovery")?;

    step("W6. restore the setup listen for the browser pass");
    let _out = cli(
        bin,
        ws,
        &[
            "config",
            "--set",
            &format!("webui.listen=127.0.0.1:{}", ws.webui_port),
        ],
    )?;
    let _ = cli(bin, ws, &["config", "--reload"])?;
    expect(health(ws.webui_port), "the setup port serves again")?;
    expect(!health(occupied), "the temporary port is released")?;

    step("W6b. `ak webui --print-url` / --json carry the auto bootstrap token; reload keeps it");
    // control-plane spec (控制台打开命令): the full URL is the one intentional
    // token-printing surface, and `webui-api` (reload 不轮换 auto token) says
    // a routine reload must not invalidate it.
    let listen = format!("127.0.0.1:{}", ws.webui_port);
    let out = cli(bin, ws, &["webui", "--print-url"])?;
    let printed = out.trim().to_string();
    let prefix = format!("http://{listen}?token=");
    expect(
        printed.starts_with(&prefix),
        &format!("--print-url prints the full auto URL, got {printed:?}"),
    )?;
    let token = printed
        .strip_prefix(&prefix)
        .or_else(|| printed.split_once("?token=").map(|(_, t)| t))
        .unwrap_or("");
    expect(
        token.len() == 64
            && token
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        &format!("the auto token is 64 lowercase hex chars, got {token:?}"),
    )?;

    let out = cli(bin, ws, &["webui", "--json"])?;
    let doc: serde_json::Value =
        serde_json::from_str(out.trim()).context("--json emits one JSON object")?;
    expect(
        doc["url"].as_str() == Some(printed.as_str()),
        &format!("--json url matches --print-url: {doc}"),
    )?;
    expect(
        doc["listen"].as_str() == Some(listen.as_str()),
        &format!("--json reports the listen address: {doc}"),
    )?;
    expect(
        doc["auth"] == "auto",
        &format!("--json reports auto mode: {doc}"),
    )?;
    expect(
        doc["opened"] == false,
        &format!("--json never opens a browser: {doc}"),
    )?;
    // The same token is what GET /v1/webui hands out (one source of truth).
    let status = webui_status(ws)?;
    expect(
        status["token"].as_str() == Some(token),
        &format!("--print-url token matches /v1/webui: {status}"),
    )?;

    let _ = cli(bin, ws, &["config", "--reload"])?;
    let out = cli(bin, ws, &["webui", "--json"])?;
    let doc2: serde_json::Value =
        serde_json::from_str(out.trim()).context("--json emits one JSON object after reload")?;
    let token2 = doc2["url"]
        .as_str()
        .and_then(|u| u.rsplit_once("?token="))
        .map(|(_, t)| t)
        .unwrap_or("");
    expect(
        token2 == token,
        &format!("a reload keeps the auto token ({token:?} -> {token2:?}): {doc2}"),
    )?;

    // webui-open-best-effort: the URL is the deliverable even when the
    // convenience steps (probe, launch) cannot run. Headless and a missing
    // launcher are the two degradations a real session can hit; both must
    // keep stdout to the bare URL and add exactly one `ak: warning:` line.
    // Only Unix-without-macOS has the DISPLAY-based headless branch.
    if cfg!(all(unix, not(target_os = "macos"))) {
        let print_out = cli(bin, ws, &["webui", "--print-url"])?;
        let expected = single_line(&print_out)
            .expect("--print-url prints exactly one URL line")
            .to_string();

        step("W6c. `ak webui` without a graphical session prints the bare URL and exits 0");
        let (ok, code, stdout, stderr) = cli_try_env(
            bin,
            ws,
            &["webui"],
            &[("DISPLAY", None), ("WAYLAND_DISPLAY", None)],
        )?;
        expect(
            ok && code == 0,
            &format!("headless `ak webui` exits 0, got {code}: {stderr:?}"),
        )?;
        expect(
            single_line(&stdout) == Some(expected.as_str()),
            &format!("stdout is exactly the --print-url URL (byte-identical), got {stdout:?}"),
        )?;
        let warning = single_line(&stderr);
        expect(
            warning.is_some_and(|w| w.starts_with("ak: warning:")),
            &format!("stderr is exactly one `ak: warning:` line, got {stderr:?}"),
        )?;
        expect(
            warning.is_some_and(|w| w.contains("no graphical session")),
            &format!("the warning names the missing graphical session, got {stderr:?}"),
        )?;

        step("W6d. `ak webui` with a missing browser launcher warns once and exits 0");
        // PATH=/nonexistent makes `xdg-open` unresolvable; the CLI itself is
        // invoked by absolute path, so only the launcher lookup is affected.
        let (ok, code, stdout, stderr) = cli_try_env(
            bin,
            ws,
            &["webui"],
            &[
                ("PATH", Some("/nonexistent")),
                ("DISPLAY", Some(":0")),
                ("WAYLAND_DISPLAY", None),
            ],
        )?;
        expect(
            ok && code == 0,
            &format!("`ak webui` with no launcher exits 0, got {code}: {stderr:?}"),
        )?;
        expect(
            single_line(&stdout) == Some(expected.as_str()),
            &format!("stdout stays the bare URL when the launcher is missing, got {stdout:?}"),
        )?;
        let warning = single_line(&stderr);
        expect(
            warning.is_some_and(|w| w.starts_with("ak: warning:")),
            &format!("stderr is exactly one `ak: warning:` line, got {stderr:?}"),
        )?;
        expect(
            warning.is_some_and(|w| w.contains("could not launch the system browser")),
            &format!("the warning names the failed launcher, got {stderr:?}"),
        )?;

        step("W6e. `ak webui` via sudo hands the browser launch back to the caller (never root)");
        if !sudo_available() || current_uid_e2e() == 0 {
            println!(
                "    skip: `sudo -n true` is unavailable (no passwordless elevation), or the \
                 harness itself is root — there is no non-root caller to hand the browser to"
            );
        } else {
            // A fake `xdg-open` first on the injected PATH records who ran it
            // and with what environment; the real browser is never launched.
            let dir = ws.root.join("handoff");
            std::fs::create_dir_all(&dir)?;
            let record = dir.join("record");
            let fake = dir.join("xdg-open");
            std::fs::write(
                &fake,
                format!(
                    "#!/bin/sh\n{{ echo \"@uid=$(id -u)\"; echo \"@arg=$1\"; env; }} > '{}'\n",
                    record.display()
                ),
            )?;
            chmod_exec(&fake)?;

            let path = format!(
                "{}:{}",
                dir.display(),
                std::env::var("PATH").unwrap_or_default()
            );
            // `; :` keeps the intermediate shell alive: `sh -c '<single>'`
            // execs its command, and the injected environment must stay on a
            // non-root ancestor instead of sudo discarding it.
            let out = Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "sudo -n '{}' --config '{}' webui; :",
                    bin.display(),
                    ws.config_arg()
                ))
                .env("WAYLAND_DISPLAY", "wayland-e2e")
                .env("XDG_RUNTIME_DIR", &dir)
                .env("PATH", &path)
                .env_remove("DISPLAY")
                .output()
                .context("run `sudo ak webui` through the injected shell")?;
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            expect(
                out.status.success(),
                &format!("`sudo ak webui` exits 0, got {}: {stderr}", out.status),
            )?;
            let url = single_line(&stdout).map(str::to_string).ok_or_else(|| {
                anyhow::anyhow!("expected exactly one URL on stdout, got {stdout:?}")
            })?;
            expect(
                url.starts_with(&format!("http://127.0.0.1:{}?token=", ws.webui_port)),
                &format!("stdout is the console URL with the bootstrap token, got {url:?}"),
            )?;

            let text = std::fs::read_to_string(&record)
                .context("the fake launcher must record the handoff")?;
            let uid = current_uid_e2e();
            expect(
                text.contains(&format!("@uid={uid}")),
                &format!("the launcher runs as the caller (uid {uid}): {text}"),
            )?;
            expect(
                text.contains(&format!("@arg={url}")),
                &format!("the launcher receives the URL printed on stdout: {text}"),
            )?;
            for want in [
                "WAYLAND_DISPLAY=wayland-e2e".to_string(),
                format!("XDG_RUNTIME_DIR={}", dir.display()),
                format!("PATH={path}"),
            ] {
                expect(
                    text.lines().any(|line| line == want),
                    &format!("the launcher sees the injected session variable {want}: {text}"),
                )?;
            }
            std::fs::remove_dir_all(&dir)?;
        }
    }

    step(
        "W7. a bare [webui] section serves the built-in default 127.0.0.1:9877 and exits with the daemon",
    );
    // Skip politely when something else owns the default port on this host.
    match std::net::TcpListener::bind("127.0.0.1:9877") {
        Err(_) => println!("    skip: 127.0.0.1:9877 is occupied on this host"),
        Ok(reserve) => {
            drop(reserve);
            let endpoint2 = control_socket_in(&ws.root.join("ws2"));
            let log2 = ws.root.join("logs2");
            let apps2 = ws.root.join("apps2");
            std::fs::create_dir_all(&log2)?;
            std::fs::create_dir_all(&apps2)?;
            // A second daemon with its own control endpoint, log dir and an
            // empty app registry — the bare `[webui]` section is the only
            // switch.
            let cfg2 = ws.root.join("daemon2.toml");
            std::fs::write(
                &cfg2,
                format!(
                    "[daemon]\nsocket = {socket}\nlog_dir = \"{}\"\nlog_level = \"warn\"\napp_dir = \"{}\"\n\n[webui]\n",
                    log2.display().to_string().replace('\\', "/"),
                    apps2.display().to_string().replace('\\', "/"),
                    socket = socket_toml_value(&endpoint2),
                ),
            )?;
            let out = std::fs::File::create(ws.root.join("daemon2.out.log"))?;
            let err = out.try_clone()?;
            let mut child = Command::new(bin)
                .arg("--config")
                .arg(&cfg2)
                .args(["daemon", "start", "--foreground"])
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err))
                .spawn()?;
            let mut up = false;
            for _ in 0..120 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                if http_ok("http://127.0.0.1:9877/api/health") {
                    up = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            expect(
                up,
                "the console serves on the default listen without an explicit listen",
            )?;
            // The console exits with the daemon (POST /v1/shutdown).
            let _ = control_http(&endpoint2, "POST", "/v1/shutdown", None);
            for _ in 0..80 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            std::thread::sleep(Duration::from_millis(300));
            expect(
                !http_ok("http://127.0.0.1:9877/api/health"),
                "the console is gone once the daemon has exited",
            )?;
        }
    }
    Ok(())
}

// -- bench smoke (add-appkeeper-bench) ----------------------------------------------

/// Build the bench binary quietly; returns its path (same profile as the
/// daemon binary we just built).
fn build_bench() -> Result<PathBuf> {
    let root = repo_root();
    let status = Command::new("cargo")
        .args(["build", "--quiet", "-p", "appkeeper-bench"])
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("failed to run cargo build -p appkeeper-bench")?;
    if !status.success() {
        bail!("cargo build -p appkeeper-bench failed");
    }
    Ok(root.join("target/debug/appkeeper-bench"))
}

/// Temp dirs that follow the bench spawn-workspace naming
/// (`ak-bench-<pid>-<nanos>`); anything present after a bench run is residue.
#[cfg(unix)]
fn bench_workspaces() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let rest = match name.strip_prefix("ak-bench-") {
                Some(r) => r,
                None => continue,
            };
            let mut parts = rest.split('-');
            let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if let (Some(a), Some(b)) = (parts.next(), parts.next())
                && numeric(a)
                && numeric(b)
                && parts.next().is_none()
            {
                out.push(e.path());
            }
        }
    }
    out
}

#[cfg(not(unix))]
fn bench_workspaces() -> Vec<PathBuf> {
    Vec::new()
}

/// Bench smoke: a short firehose run of the real `appkeeper-bench` binary
/// (spawning its own isolated daemon on a random port) — verifies the bench
/// wiring, the JSON report contract and the cleanup guarantee.
/// appkeeper-bench reentry used by the webui-driven pass below: 1000 rows at
/// 100 rows/sec (~10s) through the daemon's own pump, then exit.
const BENCH_WEBUI_APP: &str = "benchweb";
/// The same app as a whole-app management target (`<app>/all`).
const BENCH_WEBUI_APP_ALL: &str = "benchweb/all";
const BENCH_WEBUI_ROWS: u64 = 1000;

/// The bench program registered for the webui pass is produced by the real
/// `compose` scaffold (`--args`/`--restart no`), so the generated TOML is the
/// canonical rendering rather than a hand-written template. `__generate`
/// requires `--row-size`; 128 matches the bench's own default.
const BENCH_WEBUI_ARGS: &str = "__generate --row-size 128 --rows 1000 --rate 100";

/// bench-webui-integration: register a real workload through the CLI, start
/// it from the webui (a real browser), watch lines stream into the log panel,
/// then reconcile the disk log against the generator's line contract.
fn bench_webui_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("L0. bench bridge: CLI registration → webui start → dual log verification");
    let bench = build_bench()?;
    let apps = ws.root.join("apps");
    let cfg = apps.join(format!("{BENCH_WEBUI_APP}.toml"));

    // Register through the CLI exactly as a user would: `compose` scaffolds
    // the config from the executable, with the generator args and `restart =
    // "no"` (so `apply` registers it without pulling it up — the webui starts
    // it, which is the whole point of this pass).
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            bench.to_str().unwrap(),
            "--name",
            BENCH_WEBUI_APP,
            "--args",
            BENCH_WEBUI_ARGS,
            "--restart",
            "no",
        ],
    )?;
    expect(
        out.contains("generated") || cfg.is_file(),
        "compose scaffolds the bench app config",
    )?;
    let generated = std::fs::read_to_string(&cfg)?;
    expect(
        generated.contains("__generate") && generated.contains("restart"),
        "the generated config carries the generator args and restart policy",
    )?;
    // Whole-registry validate (the single-path form derives the app name from
    // the parent directory, which cannot address an `app_dir` record).
    let validated = cli(bin, ws, &["validate"])?;
    expect(
        validated.contains(BENCH_WEBUI_APP),
        "the bench app config validates",
    )?;

    // Apply registers it; `restart = "no"` keeps it stopped so the webui is
    // the only thing that starts it.
    cli(bin, ws, &["apply", BENCH_WEBUI_APP_ALL])?;
    expect(
        pid_of(ws, BENCH_WEBUI_APP)?.is_none(),
        "the bench program is registered but not started",
    )?;

    // Drive the real browser: start from the program view, then read the log
    // panel's own line count as the workload produces.
    // The console only serves with a token now; enter through the same
    // bootstrap URL `ak webui` produces (7.2's mechanism, second driver).
    let (launch, _) = webui_launch_target(ws)?;
    run_playwright_script(ws, "e2e-bench-webui.mjs", bench_webui_script(&launch))?;

    // Disk side: the pump appends every generated row to `<name>.out.log`.
    let log = ws
        .root
        .join("logs")
        .join(format!("{BENCH_WEBUI_APP}.out.log"));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if log.is_file() {
            let rows = std::fs::read_to_string(&log)?;
            let counted = rows.lines().filter(|l| l.starts_with("[out] ")).count();
            if counted as u64 >= BENCH_WEBUI_ROWS {
                break;
            }
        }
        if Instant::now() > deadline {
            bail!(
                "bench log never reached {BENCH_WEBUI_ROWS} rows at {}",
                log.display()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let disk = std::fs::read_to_string(&log)?;
    let lines: Vec<&str> = disk.lines().filter(|l| l.starts_with("[out] ")).collect();
    expect(
        lines.len() as u64 == BENCH_WEBUI_ROWS,
        &format!("disk log holds exactly {BENCH_WEBUI_ROWS} rows"),
    )?;
    // Line contract (D6): `[out] <seq> <ts> <fill>`, seq 0..rows, strictly
    // increasing — the same reconciliation the bench itself does.
    let mut last: Option<u64> = None;
    let mut ordered = true;
    for line in &lines {
        let seq = line
            .strip_prefix("[out] ")
            .and_then(|r| r.split(' ').next())
            .and_then(|s| s.parse::<u64>().ok());
        match seq {
            Some(s) => {
                if last.is_some_and(|prev| s <= prev) {
                    ordered = false;
                    break;
                }
                last = Some(s);
            }
            None => {
                ordered = false;
                break;
            }
        }
    }
    expect(ordered, "disk rows carry strictly increasing seq numbers")?;
    expect(
        last == Some(BENCH_WEBUI_ROWS - 1),
        "the last disk row is the final sequence number",
    )?;

    // Cleanup: the guard-remove contract requires stop before remove.
    cli_try(bin, ws, &["stop", BENCH_WEBUI_APP_ALL])?;
    let out = cli(bin, ws, &["remove", BENCH_WEBUI_APP_ALL])?;
    expect(
        out.contains("removed") || out.contains(BENCH_WEBUI_APP),
        "remove reports the app",
    )?;
    expect(!cfg.exists(), "the generated config is gone after remove")?;
    expect(
        pid_of(ws, BENCH_WEBUI_APP)?.is_none(),
        "no bench process survives the cleanup",
    )?;
    Ok(())
}

/// The webui script for the bench pass: click start in the program view, wait
/// for the state to turn running, then watch the log panel accumulate lines.
fn bench_webui_script(launch_url: &str) -> String {
    format!(
        r###"// Generated by xtask e2e — bench started from the console UI.
import {{ createRequire }} from 'node:module';
const require = createRequire(import.meta.url);
const {{ chromium }} = require(process.argv[2] + '/index.js');

const LAUNCH_URL = '{launch_url}';
const PROGRAM_PATH = '/app/{app}/program/{app}';
const ok = (m) => console.log('    ok: ' + m);

const browser = await chromium.launch({{ headless: true }});
const page = await browser.newPage();
page.setDefaultTimeout(15_000);
try {{
  await page.goto(LAUNCH_URL);
  // The console boots on the dashboard; the router is a History-API SPA, so
  // drive it with pushState (a `#/...` hash would not match any route).
  await page.waitForFunction(() => !!document.querySelector('ak-app'));
  await page.evaluate((path) => {{
    history.pushState({{}}, '', path);
    window.dispatchEvent(new PopStateEvent('popstate'));
  }}, PROGRAM_PATH);

  // The program view renders once the projection knows the app.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot?.querySelector('button.op-trigger');
  }});
  ok('program view shows the action trigger');

  // Start runs straight from the menu: no confirm step for a loss-free action
  // (webui-ui: 启动免确认直接执行).
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot?.querySelector('button.op-trigger')?.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot?.querySelector('ak-action-menu')?.overlayRoot?.querySelector('.menu-item[data-kind="start"]');
  }});
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.menu-item[data-kind="start"]')?.click();
  }});

  // Running state comes from the WS snapshot/deltas. The detail page is a
  // single-column flow now: PID is the first metric cell's value, not a
  // `.card` grid.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    const metrics = view?.shadowRoot?.querySelector('.metrics');
    const pid = metrics?.querySelector(':scope > li:first-child .v');
    return !!pid && /^\d+$/.test(pid.textContent.trim());
  }});
  const metricCells = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return view?.shadowRoot?.querySelectorAll('.metrics > li')?.length ?? 0;
  }});
  if (metricCells !== 7) {{
    throw new Error(
      'detail metrics panel should hold 7 cells (four facts + three trends), got ' + metricCells,
    );
  }}
  ok('the console started the bench program');

  // Log panel: rows stream in through the same ring the CLI follows.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    const viewer = view?.shadowRoot?.querySelector('ak-log-viewer');
    const scroller = viewer?.shadowRoot?.querySelector('.scroller');
    return (scroller?.querySelectorAll('.row')?.length ?? 0) > 0;
  }});
  ok('log lines stream into the console panel');

  const lines = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    const viewer = view?.shadowRoot?.querySelector('ak-log-viewer');
    const scroller = viewer?.shadowRoot?.querySelector('.scroller');
    return scroller?.textContent ?? '';
  }});
  if (!lines.includes('[out]')) {{
    throw new Error('console log panel should carry the generator lines');
  }}
  ok('console log rows match the generator line contract');
}} finally {{
  await browser.close();
}}
console.log('BENCH WEBUI PASS OK');
"###,
        launch_url = launch_url,
        app = BENCH_WEBUI_APP,
    )
}

fn bench_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("L. bench smoke: appkeeper-bench firehose cycles its own isolated daemon");
    let bench = build_bench()?;
    let json = ws.root.join("bench-report.json");
    let out = Command::new(&bench)
        .args([
            "--case",
            "firehose",
            "--log-rows",
            "20000",
            "--duration",
            "30",
            "--daemon",
            bin.to_str().unwrap(),
            "--json",
            json.to_str().unwrap(),
        ])
        .output()
        .context("run appkeeper-bench")?;
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    expect(
        out.status.success(),
        &format!("appkeeper-bench exits 0 ({stderr})"),
    )?;
    expect(
        stdout.contains("rows/s") && stdout.contains("integrity"),
        "the human-readable table lands on stdout",
    )?;
    expect(json.is_file(), "the JSON report was written")?;
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json)?)?;
    expect(v["case"] == "firehose", "the report names the case")?;
    expect(
        v["aggregate"]["rows"] == 20000,
        "the row bound is honored exactly (20000 rows)",
    )?;
    expect(
        v["aggregate"]["rows_per_sec"].as_f64().unwrap_or(0.0) > 0.0,
        "rows/s is a positive number",
    )?;
    expect(v["integrity"]["pass"] == true, "integrity passed")?;
    expect(
        v["bin_versions"]["ak"].is_string(),
        "the appkeeper version is recorded in the report",
    )?;
    expect(
        v["wall_time_secs"].as_f64().unwrap_or(0.0) > 0.0,
        "wall_time_secs is a positive number",
    )?;
    expect(
        v["aggregate"]["bytes"].as_u64().unwrap_or(0) > 0
            && v["aggregate"]["bytes_per_sec"].as_f64().unwrap_or(0.0) > 0.0,
        "bytes and bytes/s are reported",
    )?;
    expect(v["rotation_count"] == 0, "firehose rotates nothing")?;
    expect(
        v["programs"][0]["name"] == "appkeeper-bench-firehose",
        "the load program carries the bench prefix",
    )?;
    if cfg!(unix) {
        expect(
            v["daemon_rss"]["peak_kib"].as_u64().unwrap_or(0) > 0,
            "spawn mode samples the daemon RSS",
        )?;
    }
    expect(
        stderr.contains("[bench]"),
        "progress/diagnostics land on stderr",
    )?;
    expect(
        !stdout.contains("[bench]"),
        "stdout stays free of progress noise",
    )?;
    // pids_with_arg is unix-only (a /proc scan); gate at compile time so the
    // Windows build does not reference it.
    #[cfg(unix)]
    expect(
        pids_with_arg("__generate").is_empty(),
        "no leftover generator processes",
    )?;
    expect(
        bench_workspaces().is_empty(),
        "no leftover bench temp workspaces",
    )?;
    Ok(())
}

// -- tcp control endpoint pass (tcp-control-endpoint) -----------------------------

/// The `[daemon] socket` TCP form: `tcp://127.0.0.1:<port>` with the Bearer
/// token in `auth_token`. The whole pass runs against this one config; the
/// 401 scenarios re-read the SAME endpoint through a config with a wrong
/// token (the daemon-side counterpart of "the fix is in the caller's config").
struct TcpWs {
    /// The bare `host:port` for plain `http://` curls (the config carries the
    /// full `tcp://` URL itself).
    addr: String,
    token: &'static str,
    cfg: PathBuf,
}

/// Plain HTTP over the TCP control endpoint, with an optional Bearer header:
/// the same wire contract `curl_socket` exercises on the IPC form. Returns
/// (status, body).
fn tcp_get(addr: &str, path: &str, token: Option<&str>) -> Result<(u16, String)> {
    let mut cmd = Command::new("curl");
    cmd.arg("-s")
        .arg("-o")
        .arg("-")
        .arg("-w")
        .arg("\n%{http_code}")
        .arg(format!("http://{addr}{path}"));
    if let Some(t) = token {
        cmd.arg("-H").arg(format!("Authorization: Bearer {t}"));
    }
    let out = cmd.output().context("curl the tcp control endpoint")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    Ok((code.trim().parse().unwrap_or(0), body.to_string()))
}

/// The CLI against the TCP workspace's config.
fn tcp_cli(bin: &Path, ws: &TcpWs, args: &[&str]) -> Result<String> {
    let (ok, _code, combined) = tcp_cli_try(bin, ws, args);
    if !ok {
        bail!("appkeeper {args:?} failed: {combined}");
    }
    Ok(combined)
}

/// The CLI against the TCP workspace's config, expecting possible FAILURE;
/// returns (success, exit code, stdout+stderr).
fn tcp_cli_try(bin: &Path, ws: &TcpWs, args: &[&str]) -> (bool, i32, String) {
    let out = Command::new(bin)
        .arg("--config")
        .arg(&ws.cfg)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("run appkeeper {args:?}: {e}"));
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (
        out.status.success(),
        out.status.code().unwrap_or(-1),
        combined,
    )
}

fn tcp_health_ok(ws: &TcpWs) -> bool {
    matches!(tcp_get(&ws.addr, "/v1/health", None), Ok((200, _)))
}

/// Wait until the program's state is `running` (the built-in startsecs window
/// keeps it in `starting` first) and return its live pid. `ps --out json` is
/// the machine-readable projection, so the judgment is per-program exact.
fn tcp_wait_running(bin: &Path, ws: &TcpWs, program: &str) -> Result<u32> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let out = tcp_cli(bin, ws, &["ps", "--out", "json"])?;
        let v: serde_json::Value = serde_json::from_str(out.trim())
            .with_context(|| format!("status --json parses: {out:?}"))?;
        let prog = v["programs"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["name"] == program))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if prog["state"] == "running"
            && let Some(pid) = prog["pid"].as_u64()
        {
            return Ok(pid as u32);
        }
        if Instant::now() > deadline {
            bail!("{program} never reached running (tcp form): {prog}");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn tcp_wait_dead(ws: &TcpWs) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if !tcp_health_ok(ws) {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("the tcp daemon did not shut down");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// TCP form end-to-end (tcp-control-endpoint D5, tasks 4.4): the daemon and
/// every CLI subcommand speak the SAME protocol over `tcp://` as over the
/// local IPC path, admission rides `auth_token`, and both rejection paths
/// (401 with a wrong token, no-token startup) refuse loudly. The implicit
/// pull-up (`compose --apply`, background-daemon spec) is included: the probe
/// must dial the TCP endpoint from a cold start.
fn tcp_control_endpoint_pass(bin: &Path) -> Result<()> {
    step("T. tcp:// control endpoint: same protocol, Bearer admission, full CLI");

    let root = std::env::temp_dir().join(format!("ak-xtask-tcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("apps"))?;
    std::fs::create_dir_all(root.join("logs"))?;
    let port = free_port()?;
    let endpoint = format!("tcp://127.0.0.1:{port}");
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    let app_dir = root.join("apps").to_string_lossy().replace('\\', "/");
    let cfg = root.join("daemon.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\nsocket = \"{endpoint}\"\nauth_token = \"tcp-e2e-token\"\n\
             log_dir = \"{log_dir}\"\napp_dir = \"{app_dir}\"\nlog_level = \"warn\"\n\
             monitor_interval = 0.5\n\n[app-default]\nrestart = \"always\"\n"
        ),
    )?;
    let ws = TcpWs {
        addr: format!("127.0.0.1:{port}"),
        token: "tcp-e2e-token",
        cfg: cfg.clone(),
    };
    // Failure guard (the other passes' convention): the scenarios' daemon is
    // stopped through the control plane and the workspace scrubbed whether or
    // not the scenarios succeeded.
    let result = tcp_control_scenarios(bin, &ws, &root);
    let _ = tcp_get(&ws.addr, "/v1/shutdown", Some(ws.token));
    let _ = std::fs::remove_dir_all(&root);
    result
}

fn tcp_control_scenarios(bin: &Path, ws: &TcpWs, root: &Path) -> Result<()> {
    // Recomputed from the wrapper's setup so the scenario bodies stay
    // self-contained (the same values the daemon config pins).
    let endpoint = format!("tcp://{}", ws.addr);
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    let app_dir = root.join("apps").to_string_lossy().replace('\\', "/");
    // T0. The combination gate: `tcp://` without a token fails validate AND
    // the daemon refuses to boot (control-plane spec: TCP 无 token 不可启动).
    let no_token_cfg = root.join("daemon-no-token.toml");
    std::fs::write(
        &no_token_cfg,
        format!(
            "[daemon]\nsocket = \"{endpoint}\"\nlog_dir = \"{log_dir}\"\napp_dir = \"{app_dir}\"\n"
        ),
    )?;
    let out = Command::new(bin)
        .arg("--config")
        .arg(&no_token_cfg)
        .args(["validate"])
        .output()
        .context("validate a tcp:// config without auth_token")?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    expect(
        !out.status.success(),
        &format!("validate rejects tcp:// without auth_token: {combined:?}"),
    )?;
    expect(
        combined.contains("auth_token") && combined.contains("tcp://"),
        "the refusal names auth_token and the tcp:// form",
    )?;
    let no_token_log = root.join("no-token-daemon.out.log");
    let out_f = std::fs::File::create(&no_token_log)?;
    let err_f = out_f.try_clone()?;
    let mut child = Command::new(bin)
        .arg("--config")
        .arg(&no_token_cfg)
        .args(["daemon", "start", "--foreground"])
        .stdout(Stdio::from(out_f))
        .stderr(Stdio::from(err_f))
        .spawn()
        .context("spawn daemon without auth_token")?;
    let mut refused = false;
    for _ in 0..50 {
        match child.try_wait()? {
            Some(st) => {
                refused = !st.success();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    if !refused {
        let _ = child.kill();
        let _ = child.wait();
    }
    expect(
        refused,
        "the daemon exits non-zero on a tokenless tcp:// config",
    )?;
    expect(
        std::fs::read_to_string(&no_token_log)?.contains("auth_token"),
        "the startup refusal names auth_token",
    )?;

    // T1. Offline, the endpoint answers nothing: exit 3 unreachable, and the
    // implicit pull-up bring the daemon up THROUGH the tcp:// endpoint
    // (background-daemon spec: the readiness probe dials the configured
    // endpoint whatever shape it is).
    let sleep = find_sleep()?;
    let (ok, code, combined) = tcp_cli_try(bin, ws, &["ps"]);
    expect(
        !ok && code == 3 && combined.contains("unreachable"),
        &format!("offline tcp:// ps is exit-3 unreachable, got {code}: {combined:?}"),
    )?;
    let out = tcp_cli(
        bin,
        ws,
        &[
            "compose",
            sleep.to_str().unwrap(),
            "--name",
            "tcpdemo",
            "--args",
            "100000",
            "--apply",
        ],
    )?;
    expect(
        out.contains("tcpdemo"),
        &format!("offline compose --apply succeeds over tcp://: {out:?}"),
    )?;
    expect(
        root.join("apps/tcpdemo.toml").is_file(),
        "the scaffolded registration landed in app_dir",
    )?;
    expect(
        !root.join("ak.sock").exists() && !root.join("tcp.sock").exists(),
        "a tcp:// daemon creates no socket file",
    )?;

    // T2. Control subcommands over TCP with the correct token: the same
    // verbs, same outputs as the IPC form (control-plane spec: TCP 形态提供
    // 同一套端点).
    let pid = tcp_wait_running(bin, ws, "tcpdemo")?;
    let out = tcp_cli(bin, ws, &["ps"])?;
    expect(
        out.contains("tcpdemo") && out.contains("running") && !out.contains("starting"),
        &format!("ps lists the program over tcp://: {out:?}"),
    )?;
    expect(
        tcp_cli(bin, ws, &["pid", "tcpdemo"])?.trim() == pid.to_string(),
        "pid prints the live pid over tcp://",
    )?;
    // `log` rides the token'd endpoint too; the sleeper is silent, so the
    // assertion is the exit-0 round trip itself.
    tcp_cli(bin, ws, &["log", "tcpdemo", "--tail", "5"])?;
    let out = tcp_cli(
        bin,
        ws,
        &[
            "run",
            "--",
            sleep.to_str().unwrap(),
            "100000",
            "--name",
            "tcpadhoc",
        ],
    )?;
    expect(
        out.contains("tcpadhoc") && out.contains("pid"),
        &format!("ad-hoc run registers over tcp://: {out:?}"),
    )?;
    tcp_wait_running(bin, ws, "tcpadhoc")?;
    // reload + apply ride the token'd endpoint too (a disk edit enters
    // pending, reload previews it, apply lands it).
    std::fs::write(
        root.join("apps/tcpdemo.toml"),
        format!(
            "[app]\nrestart = \"always\"\n\n[program.tcpdemo]\ncommand = {:?}\nargs = [\"200000\"]\nstartsecs = 0.2\n",
            sleep.display().to_string()
        ),
    )?;
    let out = tcp_cli(bin, ws, &["config", "--reload"])?;
    expect(
        out.contains("tcpdemo") && out.contains("apply"),
        &format!("reload previews the pending change over tcp://: {out:?}"),
    )?;
    let out = tcp_cli(bin, ws, &["apply"])?;
    expect(
        out.contains("update-and-restart") && out.contains("tcpdemo"),
        &format!("apply lands the change over tcp://: {out:?}"),
    )?;
    let new_pid = tcp_wait_running(bin, ws, "tcpdemo")?;
    expect(
        new_pid != pid,
        "the changed program was restarted (pid changed)",
    )?;
    // stop + start round the gate as well.
    tcp_cli(bin, ws, &["stop", "tcpadhoc"])?;
    let (ok, _code, combined) = {
        // Starting a registered app goes through `start <app>`.
        tcp_cli_try(bin, ws, &["start", "tcpadhoc"])
    };
    expect(
        ok,
        &format!("start <app> restarts the stopped program: {combined:?}"),
    )?;
    tcp_wait_running(bin, ws, "tcpadhoc")?;
    expect(
        tcp_cli(bin, ws, &["ps", "--all"])?.contains("tcpdemo"),
        "ps --all works over tcp://",
    )?;

    // T2b. `compose up` over tcp:// submits CONTENT, not a file path
    // (control-plane spec: 远程客户端按内容提交): the caller reads the
    // declaration and posts it with its base dir, and the daemon renders the
    // relative work_dir against that base dir — the landed record proves the
    // render happened from the submitted content (the renderer joins without
    // normalizing, so `./data` shows up verbatim after the base dir).
    let tcp_proj = root.join("tcp-proj");
    let tcp_sub = tcp_proj.join("./data");
    std::fs::create_dir_all(&tcp_sub)?;
    std::fs::write(
        tcp_proj.join(DECLARATION_FILE),
        format!(
            "[program.tcp_up]\ncommand = {:?}\nargs = [\"100000\"]\nstartsecs = 0.2\nwork_dir = \"./data\"\n",
            sleep.display().to_string()
        ),
    )?;
    let out = tcp_cli(bin, ws, &["compose", "up", tcp_proj.to_str().unwrap()])?;
    expect(
        out.contains("app[tcp-proj] registered"),
        &format!("compose up registers over tcp://: {out:?}"),
    )?;
    let record_text = std::fs::read_to_string(root.join("apps/tcp-proj.toml"))?;
    let rendered_wd = format!("work_dir = \"{}\"", tcp_sub.display());
    expect(
        record_text.contains(&rendered_wd),
        &format!(
            "the record renders work_dir from the caller's base dir (want {rendered_wd:?}): \
             {record_text:?}"
        ),
    )?;
    tcp_wait_running(bin, ws, "tcp_up")?;

    // T3. Wire contract: /v1/health is credential-free, /v1/status is not
    // (control-plane spec: TCP 形态拒绝匿名请求 / 健康探测免凭据).
    let (code, _) = tcp_get(&ws.addr, "/v1/health", None)?;
    expect(code == 200, "health over tcp:// needs no credential")?;
    let (code, body) = tcp_get(&ws.addr, "/v1/status", None)?;
    expect(
        code == 401,
        &format!("anonymous /v1/status is 401, got {code}"),
    )?;
    expect(
        !body.contains("programs") && !body.contains("tcpdemo"),
        "the 401 leaks no program state",
    )?;
    let (code, _) = tcp_get(&ws.addr, "/v1/status", Some("wrong-token"))?;
    expect(code == 401, "a wrong token is 401 too")?;
    let (code, body) = tcp_get(&ws.addr, "/v1/status", Some(ws.token))?;
    expect(
        code == 200 && body.contains("tcpdemo"),
        "the right token passes",
    )?;

    // T4. A caller config with the WRONG token: 401 is a business answer —
    // exit 3, the message names auth_token, and it is NOT "unreachable"
    // (control-plane spec: TCP 凭据错误的专属提示).
    let wrong_cfg = root.join("daemon-wrong-token.toml");
    std::fs::write(
        &wrong_cfg,
        format!(
            "[daemon]\nsocket = \"{endpoint}\"\nauth_token = \"not-the-daemons-token\"\n\
             log_dir = \"{log_dir}\"\napp_dir = \"{app_dir}\"\n"
        ),
    )?;
    let out = Command::new(bin)
        .arg("--config")
        .arg(&wrong_cfg)
        .args(["ps"])
        .output()
        .context("status with a wrong token")?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    expect(
        out.status.code() == Some(3),
        &format!("a rejected credential exits 3, got {:?}", out.status.code()),
    )?;
    expect(
        combined.contains("401") && combined.contains("auth_token"),
        &format!("the error names 401 and the auth_token fix: {combined:?}"),
    )?;
    expect(
        !combined.contains("unreachable"),
        "a 401 is never phrased as daemon unreachable",
    )?;

    // T5. Shutdown through the token'd endpoint; the daemon goes away.
    tcp_cli(bin, ws, &["daemon", "shutdown"])?;
    tcp_wait_dead(ws)?;
    Ok(())
}

// -- browser pass -----------------------------------------------------------------

/// Drive the embedded console with playwright (node script via npx-resolved
/// module). Kept as a subprocess so xtask carries no node dependency.
///
/// app-id-name-desc ⑩ needs an app with a declared description, so alpha's
/// config is rewritten (metadata only — no pending, no restart) before the
/// script runs and restored afterwards.
fn browser_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("F. browser: badge appears, app-scoped apply works, result renders, custom actions run");
    let alpha = ws.root.join("app-alpha").join(DECLARATION_FILE);
    let original = std::fs::read_to_string(&alpha)?;
    // Custom-action fixtures (refine-webui-visual-actions 6.1): a declared
    // action that writes a workspace file and exits 3, so the browser can
    // prove the failure card shows the exit code AND the command really ran.
    let action_out = ws.root.join("action-e2e-out.txt");
    let _ = std::fs::remove_file(&action_out);
    let action_out_js = action_out.display().to_string().replace('\\', "/");
    let fail_command = if cfg!(windows) {
        format!("echo custom-fail & echo custom-fail>\"{action_out_js}\" & exit /b 3")
    } else {
        format!("echo custom-fail; echo custom-fail > \"{action_out_js}\"; exit 3")
    };
    let toml_string = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    // Metadata + two declared actions. Reloading before the browser starts
    // keeps pending empty (the script asserts "no pending" on entry).
    let injected = format!(
        "{}\n[program.web.action.e2e_fail]\ncommand = {}\ntimeout = 10\n\n\
         [program.web.action.e2e_ok]\ncommand = {}\ntimeout = 10\n",
        inject_app_desc(&original, "面向顾客的 Web 前端\n第二行说明"),
        toml_string(&fail_command),
        toml_string("echo custom-ok"),
    );
    std::fs::write(&alpha, injected)?;
    let run_pass = (|| -> Result<()> {
        // Declaring actions changes the program definition (not metadata),
        // so the reload publishes a pending program change; apply it so the
        // browser sees `actions` in the projection and starts from no pending.
        cli(bin, ws, &["config", "--reload"])?;
        cli(bin, ws, &["apply"])?;
        wait_projected_desc(ws, "web", "面向顾客的 Web 前端\n第二行说明")?;
        wait_pending_empty(ws)?;
        // add-webui-launch-command 7.2: enter through the same URL `ak webui`
        // produces — the auto token comes from GET /v1/webui over the control
        // socket, never from the config or this harness.
        let (launch, token) = webui_launch_target(ws)?;
        let token_literal = token
            .as_deref()
            .map(|t| format!("'{t}'"))
            .unwrap_or_else(|| "null".to_string());
        run_playwright_script(
            ws,
            "e2e-browser.mjs",
            browser_script(ws, &launch, &token_literal, &action_out_js),
        )
    })();
    std::fs::write(&alpha, &original)?;
    let _ = std::fs::remove_file(&action_out);
    let _ = cli(bin, ws, &["config", "--reload"]);
    run_pass
}

/// Resolve playwright from the npx cache (no fresh install) and run one
/// generated script against the workspace webui. Shared by every browser
/// pass; node-side asserts print `ok:` lines and failures throw.
fn run_playwright_script(ws: &Workspace, name: &str, script: String) -> Result<()> {
    let script_path = ws.root.join(name);
    std::fs::write(&script_path, script)?;

    let resolve = r#"
let candidates = [];
const envDir = process.env.HOME + '/.npm/_npx';
try {
  for (const d of require('fs').readdirSync(envDir)) {
    candidates.push(envDir + '/' + d + '/node_modules/playwright');
  }
} catch {}
const local = process.argv[2] + '/webui/node_modules/playwright';
candidates.push(local);
for (const c of candidates) {
  try { require.resolve(c + '/package.json'); console.log(c); process.exit(0); } catch {}
}
console.error('playwright not found'); process.exit(3);
"#;
    let resolve_path = ws.root.join("resolve-playwright.cjs");
    std::fs::write(&resolve_path, resolve)?;
    let pw = Command::new("node")
        .arg(&resolve_path)
        .arg(repo_root())
        .output()
        .context("resolve playwright")?;
    if !pw.status.success() {
        bail!(
            "playwright unavailable ({}): install with `npx playwright install chromium` \
             or rerun with --no-browser",
            String::from_utf8_lossy(&pw.stderr)
        );
    }
    let pw_dir = PathBuf::from(String::from_utf8_lossy(&pw.stdout).trim());

    let status = Command::new("node")
        .env("NODE_PATH", pw_dir.join(".."))
        .arg(&script_path)
        .arg(pw_dir.to_str().unwrap())
        .status()
        .context("run browser e2e script")?;
    if !status.success() {
        bail!("browser pass {name} failed with {status}");
    }
    Ok(())
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the repo")
        .to_path_buf()
}

// -- browser layout pass (fix-webui-detail-and-bar-layout) ------------------------

/// Real-browser geometry for the two layout fixes: the program detail's
/// information blocks keep their content height while the log viewer owns the
/// rest (task 1.3), and the overview bar never overflows or ellipsises a
/// metric at 390px (task 2.2). The main workspace's programs are silent
/// `sleep`s, so this pass first stages one that keeps emitting output — the
/// detail page then has live log rows below the information blocks.
fn browser_layout_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("L. browser layout: detail blocks keep their height; the 390px bar never overflows");
    if !cfg!(unix) {
        // The log-output program needs `sh` (like the revamp echo app).
        println!("    (windows: the log-output program needs sh; skipping the layout pass)");
        return Ok(());
    }
    let layout_dir = ws.root.join("layout-app");
    std::fs::create_dir_all(&layout_dir)?;
    // Spelled out (not DECLARATION_FILE) so this pass does not depend on the crate constant.
    let layout_file = layout_dir.join("appkeeper.toml");
    std::fs::write(
        &layout_file,
        "[app]\nrestart = \"always\"\n\n[program.layout-a]\ncommand = 'sh'\nargs = ['-c', 'while true; do echo layout-line; sleep 0.2; done']\nstartsecs = 0.2\n",
    )?;
    cli(
        bin,
        ws,
        &["compose", layout_file.to_str().unwrap(), "--name", "layout"],
    )?;
    cli(bin, ws, &["apply", "layout/all"])?;
    wait_running(ws, "layout-a")?;
    // The console runs in auto-token mode: a fresh browser context has no
    // session cookie, so it must enter through the same `?token=` bootstrap
    // URL `ak webui` produces (add-webui-launch-command 7.2).
    let (launch, _token) = webui_launch_target(ws)?;
    run_playwright_script(ws, "e2e-layout.mjs", layout_script(&launch))
}

/// The script `browser_layout_pass` runs. Node-side asserts print `ok:` lines;
/// failures throw and exit non-zero.
fn layout_script(launch_url: &str) -> String {
    format!(
        r###"// Generated by xtask e2e — geometry for fix-webui-detail-and-bar-layout
// 1.3 (detail blocks keep their content height; the log viewer owns the rest)
// and 2.2 (the overview bar never overflows or ellipsises at 390px).
import {{ createRequire }} from 'node:module';
const require = createRequire(import.meta.url);
const {{ chromium }} = require(process.argv[2] + '/index.js');

const LAUNCH_URL = '{launch_url}';
const ok = (m) => console.log('    ok: ' + m);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// The detail page's geometry, read through both shadow roots.
const detailGeometry = () => {{
  const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
  const host = view?.getBoundingClientRect();
  const metrics = view?.shadowRoot?.querySelector('.metrics');
  const viewer = view?.shadowRoot?.querySelector('ak-log-viewer')?.getBoundingClientRect();
  return {{
    scrollHeight: view?.scrollHeight ?? null,
    clientHeight: view?.clientHeight ?? null,
    paddingBottom: view ? parseFloat(getComputedStyle(view).paddingBottom) : null,
    host: host && {{ top: host.top, bottom: host.bottom }},
    metrics:
      metrics && {{ scrollHeight: metrics.scrollHeight, clientHeight: metrics.clientHeight }},
    viewer: viewer && {{ top: viewer.top, bottom: viewer.bottom, height: viewer.height }},
  }};
}};

const browser = await chromium.launch({{ headless: true }});
const page = await browser.newPage();
page.setDefaultTimeout(20_000);
try {{
  // -- 1.3: a running program with log output, 1440x900 --------------------
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await page.goto(LAUNCH_URL);
  // The auto token is exchanged for a session cookie before the shell mounts;
  // wait for the console, then route to the detail page.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  // layout-a emits a line every 200ms, so the log viewer below the information
  // blocks paints rows and the remaining-height layout is exercised for real.
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/app/layout/program/layout-a');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    const scroller = view?.shadowRoot
      ?.querySelector('ak-log-viewer')
      ?.shadowRoot?.querySelector('.scroller');
    return (scroller?.querySelectorAll('.row').length ?? 0) > 0;
  }});

  const tall = await page.evaluate(detailGeometry);
  if (!tall.host || !tall.metrics || !tall.viewer) {{
    throw new Error('1440x900: detail geometry hooks missing: ' + JSON.stringify(tall));
  }}
  if (tall.scrollHeight > tall.clientHeight + 1) {{
    throw new Error('1440x900: the detail page must not scroll vertically: ' + JSON.stringify(tall));
  }}
  if (tall.metrics.scrollHeight > tall.metrics.clientHeight + 1) {{
    throw new Error('1440x900: the metrics strip must not be clipped: ' + JSON.stringify(tall.metrics));
  }}
  const bottomGap = tall.host.bottom - tall.viewer.bottom;
  if (Math.abs(bottomGap - tall.paddingBottom) > 1.5) {{
    throw new Error(
      '1440x900: the log viewer must fill the remaining height (bottom gap ' +
        bottomGap.toFixed(1) + 'px vs padding ' + tall.paddingBottom + 'px): ' + JSON.stringify(tall),
    );
  }}
  if (tall.viewer.height < 260) {{
    throw new Error('1440x900: the log viewer must keep its 260px floor: ' + tall.viewer.height);
  }}
  ok('1440x900: detail page does not scroll, metrics strip whole, log viewer fills the rest');

  // -- webui-ui: 暂停跟随时手动刷新 (fix-webui-detail-and-bar-layout 3.1) ---
  // Manual refresh must keep the reading position: the offset is captured as
  // a ratio of the scrollable range and re-applied against the tail's own
  // range, so a mid-scroll view neither jumps to the top nor to the bottom.
  await page.waitForFunction(() => {{
    const scroller = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')
      ?.shadowRoot?.querySelector('.scroller');
    return !!scroller && scroller.scrollHeight - scroller.clientHeight > 200;
  }});
  // Scroll up: the viewer reads it as browsing and turns following off.
  await page.evaluate(() => {{
    const scroller = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')
      ?.shadowRoot?.querySelector('.scroller');
    if (scroller) {{
      scroller.scrollTop = Math.round((scroller.scrollHeight - scroller.clientHeight) / 2);
    }}
  }});
  await page.waitForFunction(() => {{
    const follow = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')
      ?.shadowRoot?.querySelector('.follow');
    return follow?.checked === false;
  }});
  // Capture the ratio and trigger the refresh in one synchronous step, so the
  // recorded value is exactly the one the viewer re-applies.
  const oldRatio = await page.evaluate(() => {{
    const viewer = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer');
    const scroller = viewer?.shadowRoot?.querySelector('.scroller');
    if (!scroller) throw new Error('log scroller is missing');
    const range = scroller.scrollHeight - scroller.clientHeight;
    scroller.scrollTop = Math.round(range / 2);
    const ratio = range > 0 ? scroller.scrollTop / range : 0;
    viewer?.shadowRoot?.querySelector('button.refresh')?.click();
    return ratio;
  }});
  // The fresh subscribe replays the tail; wait for the repainted rows and the
  // re-anchored offset to settle on the captured ratio.
  await page.waitForFunction(
    (want) => {{
      const viewer = document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-program-detail')
        ?.shadowRoot?.querySelector('ak-log-viewer');
      const scroller = viewer?.shadowRoot?.querySelector('.scroller');
      if (!scroller || (scroller.querySelectorAll('.row').length ?? 0) === 0) return false;
      const range = scroller.scrollHeight - scroller.clientHeight;
      return range > 0 && Math.abs(scroller.scrollTop / range - want) < 0.02;
    }},
    oldRatio,
    {{ timeout: 15_000 }},
  );
  const afterRefresh = await page.evaluate(() => {{
    const viewer = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer');
    const scroller = viewer?.shadowRoot?.querySelector('.scroller');
    const follow = viewer?.shadowRoot?.querySelector('.follow');
    const range = scroller ? scroller.scrollHeight - scroller.clientHeight : 0;
    return {{
      ratio: range > 0 ? scroller.scrollTop / range : 0,
      following: follow?.checked ?? null,
      rows: scroller?.querySelectorAll('.row').length ?? 0,
    }};
  }});
  if (afterRefresh.following !== false) {{
    throw new Error('manual refresh must keep following off: ' + JSON.stringify(afterRefresh));
  }}
  if (Math.abs(afterRefresh.ratio - oldRatio) >= 0.05) {{
    throw new Error(
      'manual refresh must keep the reading position (old ' +
        oldRatio.toFixed(3) + ' vs new ' + afterRefresh.ratio.toFixed(3) + '): ' +
        JSON.stringify(afterRefresh),
    );
  }}
  ok(
    'manual refresh keeps the reading position (ratio ' +
      oldRatio.toFixed(2) + ') and following off',
  );

  // -- 1.3: 1440x700 — the page may scroll; the metrics strip may not clip --
  await page.setViewportSize({{ width: 1440, height: 700 }});
  await sleep(250);
  const short = await page.evaluate(detailGeometry);
  if (!short.metrics || !short.viewer) {{
    throw new Error('1440x700: detail geometry hooks missing: ' + JSON.stringify(short));
  }}
  if (short.metrics.scrollHeight > short.metrics.clientHeight + 1) {{
    throw new Error('1440x700: the metrics strip must not be clipped: ' + JSON.stringify(short.metrics));
  }}
  if (short.viewer.height < 260) {{
    throw new Error('1440x700: the log viewer must keep its 260px floor: ' + short.viewer.height);
  }}
  ok('1440x700: metrics strip still whole; the detail page is allowed to scroll internally');

  // -- 2.2: 390x800 — the overview bar never overflows or ellipsises --------
  await page.setViewportSize({{ width: 390, height: 800 }});
  await sleep(300);
  const bar = await page.evaluate(() => {{
    const root = document.querySelector('ak-app')?.shadowRoot;
    const barEl = root?.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.bar');
    if (!barEl) return null;
    const rect = barEl.getBoundingClientRect();
    return {{
      innerWidth: window.innerWidth,
      docScrollWidth: document.documentElement.scrollWidth,
      docClientWidth: document.documentElement.clientWidth,
      barRight: rect.right,
      items: [...barEl.querySelectorAll('.item')].map((el) => {{
        const value = el.querySelector('.v');
        return {{
          cls: el.className,
          text: value?.textContent?.trim() ?? '',
          scrollWidth: el.scrollWidth,
          clientWidth: el.clientWidth,
          right: el.getBoundingClientRect().right,
          valueScrollWidth: value?.scrollWidth ?? 0,
          valueClientWidth: value?.clientWidth ?? 0,
        }};
      }}),
      refreshRight:
        barEl.querySelector('.refresh')?.getBoundingClientRect().right ?? null,
    }};
  }});
  if (!bar) throw new Error('390x800: overview bar hooks missing');
  if (bar.docScrollWidth > bar.docClientWidth + 1) {{
    throw new Error('390x800: the page must not gain a horizontal scrollbar: ' + JSON.stringify(bar));
  }}
  // Five cells: the config source moved into the console-info popup
  // (brand-info-popup D6), so the bar carries no truncatable cell.
  const wanted = ['item uptime', 'item monitor', 'item cpu', 'item mem'];
  const got = bar.items.map((i) => i.cls);
  if (JSON.stringify(got) !== JSON.stringify(wanted)) {{
    throw new Error('390x800: unexpected overview bar items: ' + JSON.stringify(got));
  }}
  for (const item of bar.items) {{
    if (!item.text) throw new Error('390x800: bar item ' + item.cls + ' is blank');
    if (item.scrollWidth > item.clientWidth + 1) {{
      throw new Error('390x800: bar item ' + item.cls + ' overflows horizontally: ' + JSON.stringify(item));
    }}
    // text-overflow: ellipsis only paints when scrollWidth exceeds clientWidth,
    // so this is exactly "no value is rendered with an ellipsis".
    if (item.valueScrollWidth > item.valueClientWidth + 1) {{
      throw new Error('390x800: bar value ' + item.cls + ' is truncated: ' + JSON.stringify(item));
    }}
    if (item.right > bar.barRight + 1) {{
      throw new Error('390x800: bar item ' + item.cls + ' escapes the bar: ' + JSON.stringify(item));
    }}
  }}
  if (bar.items.some((i) => i.cls.includes('config'))) {{
    throw new Error('390x800: the bar must not carry a config cell: ' + JSON.stringify(got));
  }}
  if (bar.refreshRight === null || bar.refreshRight > bar.innerWidth + 1) {{
    throw new Error('390x800: the refresh control leaves the viewport: ' + JSON.stringify(bar));
  }}
  ok('390x800: every overview bar item fits (no horizontal overflow, no ellipsised value)');

  // -- info entry at 320px: visible, opens the dialog, themes reachable -----
  // The theme switch moved into the console-info popup (brand-info-popup D5),
  // so the narrow-screen check moves with it: the entry must fit the top bar,
  // and every mode must stay clickable inside the dialog at 320px.
  await page.setViewportSize({{ width: 320, height: 800 }});
  await sleep(300);
  const entry = await page.evaluate(() => {{
    const root = document.querySelector('ak-app')?.shadowRoot;
    const btn = root?.querySelector('.info-btn');
    if (!btn) return null;
    const box = (el) => {{
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {{ x: r.x, y: r.y, right: r.right, bottom: r.bottom }};
    }};
    const hits = (a, b) => !!a && !!b && a.x < b.right && b.x < a.right && a.y < b.bottom && b.y < a.bottom;
    const self = box(btn);
    const neighbours = [
      ['drawer toggle', box(root.querySelector('.nav-toggle'))],
      ['brand name', box(root.querySelector('.brand-block .name'))],
      ['version slot', box(root.querySelector('.version'))],
    ].filter(([, other]) => hits(self, other));
    return {{
      innerWidth: window.innerWidth,
      docScrollWidth: document.documentElement.scrollWidth,
      docClientWidth: document.documentElement.clientWidth,
      entry: self,
      label: btn.getAttribute('aria-label'),
      overlaps: neighbours.map(([label]) => label),
    }};
  }});
  if (!entry || !entry.entry) throw new Error('320x800: the brand info entry is missing');
  if (entry.docScrollWidth > entry.docClientWidth + 1) {{
    throw new Error('320x800: the page must not gain a horizontal scrollbar: ' + JSON.stringify(entry));
  }}
  if (entry.entry.right > entry.innerWidth + 1) {{
    throw new Error('320x800: the info entry leaves the viewport: ' + JSON.stringify(entry));
  }}
  if (!entry.label) throw new Error('320x800: the info entry has no accessible name');
  if (entry.overlaps.length > 0) {{
    throw new Error('320x800: the info entry overlaps the ' + entry.overlaps.join(', ') + ': ' + JSON.stringify(entry));
  }}
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.info-btn')?.click();
  }});
  await page.waitForFunction(() =>
    !!document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-info-dialog')
      ?.shadowRoot?.querySelector('dialog[open]'),
  );
  const appearance = await page.evaluate(() => {{
    const root = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-info-dialog')?.shadowRoot;
    const btns = [...(root?.querySelectorAll('.theme-btn') ?? [])];
    const dialog = root?.querySelector('dialog')?.getBoundingClientRect() ?? null;
    return {{
      innerWidth: window.innerWidth,
      docScrollWidth: document.documentElement.scrollWidth,
      docClientWidth: document.documentElement.clientWidth,
      dialog: dialog ? {{ x: dialog.x, right: dialog.right, bottom: dialog.bottom }} : null,
      modes: btns.map((el) => el.dataset.mode),
      outside: btns.filter((el) => {{
        const b = el.getBoundingClientRect();
        return b.x < -1 || b.right > window.innerWidth + 1;
      }}).length,
    }};
  }});
  if (!appearance.dialog) throw new Error('320x800: the info dialog did not open');
  if (appearance.docScrollWidth > appearance.docClientWidth + 1) {{
    throw new Error('320x800: the dialog must not add a horizontal scrollbar: ' + JSON.stringify(appearance));
  }}
  if (appearance.outside > 0) {{
    throw new Error('320x800: a theme mode leaves the viewport: ' + JSON.stringify(appearance));
  }}
  if (appearance.modes.length !== 3 || !['system', 'dark', 'light'].every((m) => appearance.modes.includes(m))) {{
    throw new Error('320x800: unexpected theme modes: ' + JSON.stringify(appearance));
  }}
  // Trial clicks prove each mode is reachable at this width: playwright pierces
  // the shadow root and checks the element actually receives the pointer event.
  for (const mode of appearance.modes) {{
    await page.locator('.theme-btn[data-mode="' + mode + '"]').click({{ trial: true, timeout: 3000 }});
  }}
  await page.keyboard.press('Escape');
  await page.waitForFunction(
    () => !document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-info-dialog'),
  );
  const focusBack = await page.evaluate(() =>
    !!document
      .querySelector('ak-app')
      ?.shadowRoot?.activeElement?.classList?.contains('info-btn'),
  );
  if (!focusBack) {{
    throw new Error('320x800: closing the info dialog must hand focus back to the entry');
  }}
  ok('320x800: the info entry fits, opens the dialog, all three themes clickable');

  // -- collapsed rail: the same theme entry survives the 56px track --------
  // brand-info-popup D7: collapsing the sidebar must not cost the theme entry.
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await new Promise((r) => setTimeout(r, 200));
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.nav-collapse')?.click();
  }});
  await page.waitForFunction(() =>
    document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('nav')
      ?.getAttribute('data-collapsed') === 'true',
  );
  const collapsed = await page.evaluate(() => {{
    const root = document.querySelector('ak-app')?.shadowRoot;
    const nav = root?.querySelector('nav');
    const btn = root?.querySelector('.info-btn');
    const navRect = nav?.getBoundingClientRect();
    const btnRect = btn?.getBoundingClientRect();
    return {{
      railWidth: navRect?.width ?? 0,
      entryVisible: !!btnRect && btnRect.width > 0 && btnRect.height > 0,
      insideRail:
        !!btnRect && !!navRect && btnRect.left >= navRect.left - 1 && btnRect.right <= navRect.right + 1,
      // The whole text column (name + version) leaves the rail; a hidden
      // ancestor still reports its child's own display, so measure the
      // column and a child's box instead.
      textHidden:
        getComputedStyle(root.querySelector('.brand .brand-text')).display === 'none',
      nameBox: (root.querySelector('.brand .name')?.getBoundingClientRect().width ?? 0),
      versionBox: (root.querySelector('.version')?.getBoundingClientRect().width ?? 0),
    }};
  }});
  if (Math.abs(collapsed.railWidth - 56) > 1) {{
    throw new Error('collapsed: the rail must be 56px: ' + JSON.stringify(collapsed));
  }}
  if (!collapsed.entryVisible || !collapsed.insideRail) {{
    throw new Error('collapsed: the info entry must stay visible inside the rail: ' + JSON.stringify(collapsed));
  }}
  if (!collapsed.textHidden || collapsed.nameBox > 0 || collapsed.versionBox > 0) {{
    throw new Error('collapsed: the rail must hide the name and version: ' + JSON.stringify(collapsed));
  }}
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.info-btn')?.click();
  }});
  await page.waitForFunction(() =>
    !!document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-info-dialog')
      ?.shadowRoot?.querySelector('dialog[open]'),
  );
  const collapsedModes = await page.evaluate(() => {{
    const dlg = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-info-dialog')?.shadowRoot;
    return [...(dlg?.querySelectorAll('.theme-btn') ?? [])].map((el) => el.dataset.mode);
  }});
  if (collapsedModes.length !== 3) {{
    throw new Error('collapsed: the dialog must offer three modes: ' + JSON.stringify(collapsedModes));
  }}
  for (const mode of collapsedModes) {{
    await page.locator('.theme-btn[data-mode="' + mode + '"]').click({{ trial: true, timeout: 3000 }});
  }}
  await page.locator('.theme-btn[data-mode="light"]').click();
  await page.waitForFunction(() =>
    !document.documentElement.classList.contains('wa-dark'),
  );
  await page.keyboard.press('Escape');
  await page.waitForFunction(
    () => !document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-info-dialog'),
  );
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.nav-collapse')?.click();
  }});
  await page.waitForFunction(() =>
    document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('nav')
      ?.getAttribute('data-collapsed') === 'false',
  );
  ok('collapsed 56px rail keeps the info entry and the three-way theme switch');
}} finally {{
  await browser.close();
}}
console.log('BROWSER LAYOUT PASS OK');
"###,
        launch_url = launch_url,
    )
}

// -- browser log-reading pass (webui-resilience-and-log-reading) -------------

/// Real-browser checks for the log reader (task 7.2): ANSI SGR lines render as
/// coloured text with no visible escape characters, in-buffer search highlights
/// and jumps, copy yields plain text, download keeps the raw bytes under
/// `<program>-<stream>-<timestamp>.log`, and the projection/toolbar carry the
/// program's effective byte budget (`log_buffer_bytes`).
fn browser_log_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step("M. browser log reading: ANSI colours, search, copy and download");
    if !cfg!(unix) {
        // The colour source is a `sh` loop (like the layout pass).
        println!("    (windows: the ANSI log program needs sh; skipping the log-reading pass)");
        return Ok(());
    }
    let log_dir = ws.root.join("log-app");
    std::fs::create_dir_all(&log_dir)?;
    let log_file = log_dir.join("appkeeper.toml");
    // The TOML basic string doubles the shell's backslashes, so `printf` emits
    // real ESC (0x1b) bytes into the captured stdout stream.
    std::fs::write(
        &log_file,
        r#"[app]
restart = "always"

[program.log-a]
command = 'sh'
args = ['-c', "while true; do printf '\\033[32mGREEN\\033[0m plain text\\n'; printf 'err-line\\n' >&2; sleep 0.2; done"]
startsecs = 0.2
log = { buffer_size = "1MB" }
"#,
    )?;
    cli(
        bin,
        ws,
        &["compose", log_file.to_str().unwrap(), "--name", "logread"],
    )?;
    cli(bin, ws, &["apply", "logread/all"])?;
    wait_running(ws, "log-a")?;
    // Control-plane projection: daemon default bytes, the program override,
    // and no legacy line-count field anywhere.
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    expect(
        status["daemon"]["log_buffer_bytes"].as_u64() == Some(2 * 1024 * 1024),
        &format!(
            "daemon.log_buffer_bytes is the 2MB default: {}",
            status["daemon"]
        ),
    )?;
    expect(
        status["daemon"].get("log_buffer_lines").is_none(),
        "the legacy daemon.log_buffer_lines field is gone from /v1/status",
    )?;
    let log_a = status["programs"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"].as_str() == Some("log-a")))
        .cloned()
        .context("log-a in /v1/status")?;
    expect(
        log_a["log_buffer_bytes"].as_u64() == Some(1024 * 1024),
        &format!("log-a projects its log.buffer_size override: {log_a}"),
    )?;
    expect(
        log_a.get("log_buffer_lines").is_none(),
        "the legacy program log_buffer_lines field is gone from /v1/status",
    )?;
    let (launch, _token) = webui_launch_target(ws)?;
    let run = run_playwright_script(ws, "e2e-log-reading.mjs", log_reading_script(&launch));
    // The loop never exits on its own; stop it so later passes see no load.
    let _ = cli(bin, ws, &["stop", "logread", "log-a"]);
    run
}

/// The script `browser_log_pass` runs.
fn log_reading_script(launch_url: &str) -> String {
    format!(
        r###"// Generated by xtask e2e — webui-resilience-and-log-reading 7.2
// (ANSI colours, no visible escapes, in-buffer search, copy / download).
import {{ createRequire }} from 'node:module';
import fs from 'node:fs';
const require = createRequire(import.meta.url);
const {{ chromium }} = require(process.argv[2] + '/index.js');

const LAUNCH_URL = '{launch_url}';
const ORIGIN = new URL(LAUNCH_URL).origin;
const DETAIL_PATH = '/app/logread/program/log-a';
const ok = (m) => console.log('    ok: ' + m);

const browser = await chromium.launch({{ headless: true }});
const context = await browser.newContext();
await context.grantPermissions(['clipboard-read', 'clipboard-write'], {{ origin: ORIGIN }});
const page = await context.newPage();
page.setDefaultTimeout(20_000);
try {{
  await page.goto(LAUNCH_URL);
  await page.bringToFront();
  await page.waitForFunction(() => {{
    const bar = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  await page.evaluate((path) => {{
    history.pushState({{}}, '', path);
    window.dispatchEvent(new PopStateEvent('popstate'));
  }}, DETAIL_PATH);
  await page.waitForFunction(() => {{
    const scroller = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')
      ?.shadowRoot?.querySelector('.scroller');
    return (scroller?.querySelectorAll('.row').length ?? 0) > 0;
  }});
  ok('program detail streams the ANSI log lines');

  // -- ANSI rendering: green SGR becomes a colour, escapes stay invisible ---
  const ansi = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    const spans = root ? [...root.querySelectorAll('.row span')] : [];
    const green = spans.find((s) => s.textContent === 'GREEN');
    return {{
      colour: green ? getComputedStyle(green).color : null,
      text: root?.querySelector('.scroller')?.textContent ?? '',
    }};
  }});
  if (ansi.colour !== 'rgb(13, 188, 121)') {{
    throw new Error('the green SGR run must render as rgb(13, 188, 121), got ' + ansi.colour);
  }}
  if (ansi.text.includes('\u001b') || ansi.text.includes('^[')) {{
    throw new Error('the log panel must not show ANSI escape characters');
  }}
  if (!ansi.text.includes('GREEN plain text')) {{
    throw new Error('the coloured line text must stay readable');
  }}
  ok('ANSI SGR renders as colour; no escape characters are visible');

  // -- projection: daemon default + the program override --------------------
  const projection = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    if (!res.ok) throw new Error('/api/overview answered ' + res.status);
    return res.json();
  }});
  if (projection.daemon?.log_buffer_bytes !== 2 * 1024 * 1024) {{
    throw new Error('daemon.log_buffer_bytes must be the 2MB default: ' + JSON.stringify(projection.daemon));
  }}
  if ('log_buffer_lines' in (projection.daemon ?? {{}})) {{
    throw new Error('daemon.log_buffer_lines must be gone from the projection');
  }}
  const logA = (projection.programs ?? []).find((p) => p.name === 'log-a');
  if (logA?.log_buffer_bytes !== 1024 * 1024) {{
    throw new Error('log-a must project its log.buffer_size override: ' + JSON.stringify(logA));
  }}
  if ('log_buffer_lines' in (logA ?? {{}})) {{
    throw new Error('program log_buffer_lines must be gone from the projection');
  }}
  ok('projection carries daemon + program log_buffer_bytes (program override 1MB)');

  // -- buffer-cap note: the program's effective byte budget -----------------
  const meta = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    return root?.querySelector('.meta')?.textContent?.trim() ?? '';
  }});
  if (!meta.includes('缓冲上限 1.0 MB')) {{
    throw new Error('the line-count note must name the program byte budget (1.0 MB): ' + JSON.stringify(meta));
  }}
  if (meta.includes('2.0 MB')) {{
    throw new Error('the note must use the program override, not the daemon default: ' + JSON.stringify(meta));
  }}
  ok('the toolbar names the effective program buffer byte cap (1.0 MB)');

  // -- in-buffer search: highlight every match, then jump to a visible row --
  await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    const input = root?.querySelector('input.search-input');
    if (!input) throw new Error('search input missing');
    input.value = 'GREEN';
    input.dispatchEvent(new Event('input', {{ bubbles: true }}));
  }});
  await page.waitForFunction(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    return (root?.querySelectorAll('mark').length ?? 0) > 0;
  }});
  const marked = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    return {{
      marks: root?.querySelectorAll('mark').length ?? 0,
      count: root?.querySelector('.search-count')?.textContent?.trim() ?? '',
    }};
  }});
  if (marked.marks < 2 || !/^\d+ 处$/.test(marked.count)) {{
    throw new Error('search must highlight every buffered match: ' + JSON.stringify(marked));
  }}
  await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    root?.querySelector('button.search-nav.next')?.click();
  }});
  const jumped = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    const scroller = root?.querySelector('.scroller');
    const mark = root?.querySelector('mark[data-active]');
    const row = mark?.closest('.row');
    const sr = scroller?.getBoundingClientRect();
    const rr = row?.getBoundingClientRect();
    return {{
      active: !!mark,
      visible: !!sr && !!rr && rr.top >= sr.top - 1 && rr.top < sr.bottom,
      count: root?.querySelector('.search-count')?.textContent?.trim() ?? '',
    }};
  }});
  if (!jumped.active || !jumped.visible || !/^1\/\d+$/.test(jumped.count)) {{
    throw new Error('the next-match jump must land on a visible highlighted row: ' + JSON.stringify(jumped));
  }}
  ok('search highlights every match and jumps to a visible row');

  // -- copy: plain text, ANSI stripped --------------------------------------
  await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    root?.querySelector('button.copy')?.click();
  }});
  await page.waitForFunction(async () => {{
    try {{
      return (await navigator.clipboard.readText()).includes('GREEN');
    }} catch {{
      return false;
    }}
  }}, null, {{ timeout: 5000 }});
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  if (copied.includes('\u001b') || copied.includes('^[')) {{
    throw new Error('copy must strip ANSI control sequences: ' + JSON.stringify(copied.slice(0, 80)));
  }}
  if (!copied.includes('GREEN plain text')) {{
    throw new Error('copy must carry the buffer text: ' + JSON.stringify(copied.slice(0, 80)));
  }}
  ok('copy yields plain text without ANSI control sequences');

  // -- download: raw bytes keep ANSI; the name carries program/stream/time --
  const [download] = await Promise.all([
    page.waitForEvent('download'),
    page.evaluate(() => {{
      const root = document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-program-detail')
        ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
      root?.querySelector('button.download')?.click();
    }}),
  ]);
  const name = download.suggestedFilename();
  if (!/^log-a-stdout-\d{{8}}-\d{{6}}\.log$/.test(name)) {{
    throw new Error('download name must be <program>-<stream>-<timestamp>.log: ' + name);
  }}
  const saved = await download.path();
  const raw = fs.readFileSync(saved, 'utf8');
  if (!raw.includes('\u001b[32mGREEN\u001b[0m')) {{
    throw new Error('download must keep the raw ANSI bytes: ' + JSON.stringify(raw.slice(0, 80)));
  }}
  ok('download keeps raw bytes (ANSI intact) and names the file by program/stream/time');

  const note = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    return root?.querySelector('.buffer-note')?.textContent?.trim() ?? '';
  }});
  if (!note.includes('当前缓冲')) {{
    throw new Error('the toolbar must mark copy/download as current-buffer only: ' + JSON.stringify(note));
  }}
  ok('the toolbar marks copy/download as current-buffer only');
}} finally {{
  await browser.close();
}}
console.log('BROWSER LOG READING PASS OK');
"###,
        launch_url = launch_url,
    )
}

// -- browser density pass (webui-overview-redesign 1.1–2.3) -------------------

/// Real-browser checks for the density rework: 28px data rows, inline SVG
/// icons (no character glyphs), a wrapping log toolbar whose labels stay on
/// one line at 1280px, an action-menu overlay that never shifts the page, and
/// the wide-screen sidebar collapse (rail, persistence, selection).
fn browser_density_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step(
        "N. browser density: 28px rows, inline SVG icons, wrapping toolbar, menu overlay, sidebar collapse",
    );
    if !cfg!(unix) {
        // The log source is a sh loop (like the layout pass).
        println!("    (windows: the density log program needs sh; skipping the density pass)");
        return Ok(());
    }
    let dir = ws.root.join("density-app");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("appkeeper.toml");
    std::fs::write(
        &file,
        "[app]\nrestart = \"always\"\n\n[program.density-a]\ncommand = 'sh'\nargs = ['-c', \"while true; do echo density-line; sleep 0.2; done\"]\nstartsecs = 0.2\n\n[program.density-b]\ncommand = 'sh'\nargs = ['-c', 'sleep 3000']\nstartsecs = 0.2\n",
    )?;
    cli(
        bin,
        ws,
        &["compose", file.to_str().unwrap(), "--name", "density"],
    )?;
    cli(bin, ws, &["apply", "density/all"])?;
    wait_running(ws, "density-a")?;
    let (launch, _token) = webui_launch_target(ws)?;
    let run = run_playwright_script(ws, "e2e-density.mjs", density_script(&launch));
    // Both programs are long-lived; stop them so later passes see no load.
    let _ = cli(bin, ws, &["stop", "density", "density-a"]);
    let _ = cli(bin, ws, &["stop", "density", "density-b"]);
    run
}

/// The script that browser_density_pass runs.
fn density_script(launch_url: &str) -> String {
    format!(
        r###"// Generated by xtask e2e — webui-overview-redesign 1.1–2.3
// (density rows, inline SVG icons, wrapping toolbar, menu overlay, sidebar collapse).
import {{ createRequire }} from 'node:module';
const require = createRequire(import.meta.url);
const {{ chromium }} = require(process.argv[2] + '/index.js');

const LAUNCH_URL = '{launch_url}';
const ok = (m) => console.log('    ok: ' + m);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// Characters the spec bans as icons (webui-visual-system: 图标体系).
const BANNED = ['▸', '▾', '⋯', '✕', '✖', '↑', '↓', '▶', '⟳', '■', '⚙', '▤', '⏭', '↻', '◌', '◍', '⏹', '•'];

const shell = () => document.querySelector('ak-app');
const dash = () => shell()?.shadowRoot?.querySelector('ak-dashboard')?.shadowRoot;
const detail = () => shell()?.shadowRoot?.querySelector('ak-program-detail');

const browser = await chromium.launch({{ headless: true }});
const page = await browser.newPage();
page.setDefaultTimeout(20_000);
try {{
  await page.setViewportSize({{ width: 1280, height: 900 }});
  await page.goto(LAUNCH_URL);
  await page.waitForFunction(() => {{
    const bar = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  // The density app's rows must be projected before anything is measured.
  await page.waitForFunction(() => {{
    const d = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard')?.shadowRoot;
    for (const t of d?.querySelectorAll('ak-program-table') ?? []) {{
      if ((t.shadowRoot?.querySelectorAll('tbody tr[data-program]')?.length ?? 0) > 0) return true;
    }}
    return false;
  }});

  // -- 1.1 / 2.3: one 28px band per program row and sidebar node -----------
  const rows = await page.evaluate(() => {{
    const out = [];
    const d = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard')?.shadowRoot;
    for (const t of d?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of t.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        const badge = tr.querySelector('td.status ak-status-badge');
        const svg = badge?.shadowRoot?.querySelector('.glyph svg');
        const sr = svg?.getBoundingClientRect();
        const trigger = tr.querySelector('.op-trigger');
        out.push({{
          program: tr.getAttribute('data-program'),
          state: tr.getAttribute('data-status'),
          height: tr.getBoundingClientRect().height,
          notes: !!tr.querySelector('td.status .note'),
          glyphChildren: svg?.childElementCount ?? 0,
          glyphVisible: !!sr && sr.width > 0 && sr.height > 0,
          triggerHeight: trigger ? trigger.getBoundingClientRect().height : null,
        }});
      }}
    }}
    return out;
  }});
  if (rows.length === 0) throw new Error('dashboard rendered no program rows');
  for (const row of rows) {{
    if (row.notes) continue; // a wrapped reason legitimately grows that row
    if (row.height < 27 || row.height > 29) {{
      throw new Error(
        'program row ' + row.program + ' must sit on the 28px band, got ' + row.height.toFixed(1),
      );
    }}
    if (row.triggerHeight !== null && (row.triggerHeight < 24 || row.triggerHeight > 29)) {{
      throw new Error(
        'row-tail trigger for ' + row.program + ' must keep a 24-28px hit area, got ' +
          row.triggerHeight.toFixed(1),
      );
    }}
  }}
  ok('every program row sits on the 28px band with a 24px+ row-tail trigger (' + rows.length + ' rows)');

  const treeRows = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-console-tree')?.shadowRoot;
    return [...(root?.querySelectorAll('a.prog, a.app-link') ?? [])].map((a) => ({{
      name: a.getAttribute('data-program') ?? a.querySelector('.name')?.textContent?.trim() ?? '',
      height: a.getBoundingClientRect().height,
    }}));
  }});
  if (treeRows.length === 0) throw new Error('sidebar tree lists no nodes');
  for (const node of treeRows) {{
    if (node.height < 27 || node.height > 29) {{
      throw new Error(
        'sidebar node ' + node.name + ' must sit on the 28px band, got ' + node.height.toFixed(1),
      );
    }}
  }}
  ok('every sidebar node sits on the 28px band (' + treeRows.length + ' nodes)');

  // -- 1.2 / 1.3: badges and controls render real SVG graphics -------------
  for (const row of rows) {{
    if (row.glyphChildren === 0) {{
      throw new Error('status badge for ' + row.program + ' has no SVG child nodes');
    }}
    if (!row.glyphVisible) {{
      throw new Error('status badge for ' + row.program + ' has an invisible shape glyph');
    }}
  }}
  const glyphText = await page.evaluate(() => {{
    const out = [];
    const walk = (root) => {{
      out.push(root.textContent ?? '');
      for (const el of root.querySelectorAll('*')) if (el.shadowRoot) walk(el.shadowRoot);
    }};
    walk(document);
    return out.join('\n');
  }});
  const used = BANNED.filter((c) => glyphText.includes(c));
  if (used.length > 0) {{
    throw new Error('character glyphs used as icons: ' + used.join(' '));
  }}
  ok('every status badge renders a visible SVG shape; no character glyphs anywhere');

  // -- 2.1: the log toolbar keeps every label on one line at 1280px ------
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/app/density/program/density-a');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const scroller = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot?.querySelector('.scroller');
    return (scroller?.querySelectorAll('.row').length ?? 0) > 0;
  }});

  const toolbar = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('ak-log-viewer')?.shadowRoot;
    const bar = root?.querySelector('.toolbar');
    if (!bar) return null;
    const controls = [...bar.children].map((el) => ({{
      cls: typeof el.className === 'string' ? el.className : '',
      height: el.getBoundingClientRect().height,
      scrollWidth: el.scrollWidth,
      clientWidth: el.clientWidth,
    }}));
    return {{
      wrap: getComputedStyle(bar).flexWrap,
      scrollWidth: bar.scrollWidth,
      clientWidth: bar.clientWidth,
      controls,
    }};
  }});
  if (!toolbar) throw new Error('log toolbar is missing');
  if (toolbar.wrap !== 'wrap') {{
    throw new Error('the log toolbar must wrap instead of compressing: ' + toolbar.wrap);
  }}
  if (toolbar.scrollWidth > toolbar.clientWidth + 1) {{
    throw new Error(
      'the log toolbar overflows its row at 1280px: ' +
        toolbar.scrollWidth + ' > ' + toolbar.clientWidth,
    );
  }}
  const BOXED = ['tabs', 'follow', 'palette-select', 'refresh', 'copy', 'download', 'search-input', 'search-nav'];
  for (const control of toolbar.controls) {{
    const boxed = BOXED.some((c) => control.cls.split(/\s+/).includes(c));
    // A label compressed to its first character or folded onto two lines
    // shows up as a control taller than the 32px control height.
    if (boxed && (control.height < 31 || control.height > 33)) {{
      throw new Error(
        'toolbar control ' + control.cls + ' must be 32px tall, got ' + control.height.toFixed(1),
      );
    }}
    if (control.scrollWidth > control.clientWidth + 1) {{
      throw new Error(
        'toolbar control ' + control.cls + ' clips its label (' +
          control.scrollWidth + ' > ' + control.clientWidth + ')',
      );
    }}
  }}
  ok('log toolbar wraps, every control keeps 32px and a complete single-line label at 1280px');

  // -- design D11: opening the menu (and its confirm step) never shifts ----
  const beforeMenu = await page.evaluate(() => ({{
    docScrollWidth: document.documentElement.scrollWidth,
    docClientWidth: document.documentElement.clientWidth,
    scrollX: window.scrollX,
    scrollY: window.scrollY,
    viewScrollLeft:
      document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail')?.scrollLeft ?? 0,
  }}));
  await page.evaluate(() => {{
    document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')
      ?.shadowRoot?.querySelector('button.op-trigger')?.click();
  }});
  await page.waitForFunction(
    () =>
      !!document
        .querySelector('[data-ak-action-menu-portal]')
        ?.shadowRoot?.querySelector('.overlay[role="menu"]'),
  );
  const menuGeometry = await page.evaluate(() => {{
    const overlay = document
      .querySelector('[data-ak-action-menu-portal]')
      ?.shadowRoot?.querySelector('.overlay[role="menu"]');
    const r = overlay?.getBoundingClientRect();
    return {{
      position: overlay ? getComputedStyle(overlay).position : null,
      inViewport:
        !!r &&
        r.left >= -0.5 &&
        r.right <= innerWidth + 0.5 &&
        r.top >= -0.5 &&
        r.bottom <= innerHeight + 0.5,
      docScrollWidth: document.documentElement.scrollWidth,
      scrollX: window.scrollX,
      scrollY: window.scrollY,
      viewScrollLeft:
        document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail')?.scrollLeft ?? 0,
    }};
  }});
  if (menuGeometry.position !== 'fixed') {{
    throw new Error('the menu overlay must be viewport-fixed, got ' + menuGeometry.position);
  }}
  if (!menuGeometry.inViewport) {{
    throw new Error('the menu overlay must stay inside the viewport: ' + JSON.stringify(menuGeometry));
  }}
  if (menuGeometry.docScrollWidth > menuGeometry.docClientWidth + 1) {{
    throw new Error('opening the menu must not create horizontal scrolling');
  }}
  if (
    menuGeometry.docScrollWidth !== beforeMenu.docScrollWidth ||
    menuGeometry.scrollX !== beforeMenu.scrollX ||
    menuGeometry.scrollY !== beforeMenu.scrollY ||
    menuGeometry.viewScrollLeft !== beforeMenu.viewScrollLeft
  ) {{
    throw new Error(
      'opening the menu must not move the page: ' + JSON.stringify({{ beforeMenu, menuGeometry }}),
    );
  }}

  // Confirm step: the same overlay morphs, still without shifting the page.
  await page.evaluate(() => {{
    document
      .querySelector('[data-ak-action-menu-portal]')
      ?.shadowRoot?.querySelector('.menu-item[data-kind="restart"]')?.click();
  }});
  await page.waitForFunction(
    () =>
      !!document
        .querySelector('[data-ak-action-menu-portal]')
        ?.shadowRoot?.querySelector('.confirm-action'),
  );
  const confirmGeometry = await page.evaluate(() => ({{
    docScrollWidth: document.documentElement.scrollWidth,
    scrollX: window.scrollX,
    scrollY: window.scrollY,
  }}));
  if (
    confirmGeometry.docScrollWidth !== beforeMenu.docScrollWidth ||
    confirmGeometry.scrollX !== beforeMenu.scrollX ||
    confirmGeometry.scrollY !== beforeMenu.scrollY
  ) {{
    throw new Error('the confirm step must not move the page: ' + JSON.stringify(confirmGeometry));
  }}
  ok('menu and confirm step are viewport-fixed and never move the page or add horizontal scroll');

  // Esc walks back out; nothing was restarted.
  await page.keyboard.press('Escape');
  await sleep(80);
  await page.keyboard.press('Escape');
  await page.waitForFunction(
    () =>
      !document
        .querySelector('[data-ak-action-menu-portal]')
        ?.shadowRoot?.querySelector('.overlay'),
  );
  ok('Escape closes the overlay without executing anything');

  // -- 2.3: wide-screen sidebar collapse ----------------------------------
  const before = await page.evaluate(() => ({{
    navWidth:
      document.querySelector('ak-app')?.shadowRoot?.querySelector('nav')?.getBoundingClientRect()
        .width ?? 0,
    outletWidth:
      document.querySelector('ak-app')?.shadowRoot?.querySelector('.outlet')?.getBoundingClientRect()
        .width ?? 0,
    docScrollWidth: document.documentElement.scrollWidth,
    docClientWidth: document.documentElement.clientWidth,
  }}));
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.nav-collapse')?.click();
  }});
  await sleep(200);
  const collapsed = await page.evaluate(() => ({{
    flag: document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('nav')?.getAttribute('data-collapsed'),
    navWidth:
      document.querySelector('ak-app')?.shadowRoot?.querySelector('nav')?.getBoundingClientRect()
        .width ?? 0,
    outletWidth:
      document.querySelector('ak-app')?.shadowRoot?.querySelector('.outlet')?.getBoundingClientRect()
        .width ?? 0,
    docScrollWidth: document.documentElement.scrollWidth,
    docClientWidth: document.documentElement.clientWidth,
    stored: localStorage.getItem('ak.sidebar_collapsed'),
    active:
      document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('.rail [data-active="true"]')
        ?.getAttribute('href') ?? null,
    treeVisible:
      (document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-console-tree')?.getBoundingClientRect().width ?? 0) > 0,
  }}));
  if (collapsed.flag !== 'true') throw new Error('the nav must switch to collapsed');
  if (!(collapsed.navWidth < before.navWidth - 100)) {{
    throw new Error(
      'the collapsed rail must be much narrower: ' + collapsed.navWidth + ' vs ' + before.navWidth,
    );
  }}
  if (!(collapsed.outletWidth > before.outletWidth + 100)) {{
    throw new Error(
      'the content column must take the freed width: ' +
        collapsed.outletWidth + ' vs ' + before.outletWidth,
    );
  }}
  if (collapsed.docScrollWidth > collapsed.docClientWidth + 1) {{
    throw new Error('collapsing the sidebar must not add horizontal scrolling');
  }}
  if (collapsed.stored !== 'true') throw new Error('the collapse state must persist to localStorage');
  if (collapsed.active !== '/app/density') {{
    throw new Error('the rail must keep the current selection identifiable, got ' + collapsed.active);
  }}
  if (collapsed.treeVisible) throw new Error('the tree must leave the flow while collapsed');
  ok(
    'collapse narrows the rail (' + collapsed.navWidth.toFixed(0) + 'px) and widens the content column (' +
      collapsed.outletWidth.toFixed(0) + 'px) without horizontal scroll; selection stays visible',
  );

  // Persistence: a reload keeps it collapsed.
  await page.reload();
  await page.waitForFunction(() => {{
    const bar = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  const reloaded = await page.evaluate(() =>
    document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('nav')?.getAttribute('data-collapsed'),
  );
  if (reloaded !== 'true') throw new Error('the collapse state must survive a reload, got ' + reloaded);
  ok('the collapsed sidebar survives a reload');

  // Expanding restores the tree with the selection intact.
  await page.evaluate(() => {{
    document.querySelector('ak-app')?.shadowRoot?.querySelector('.nav-collapse')?.click();
  }});
  await sleep(200);
  const expanded = await page.evaluate(() => {{
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-console-tree')?.shadowRoot;
    return {{
      flag: document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('nav')?.getAttribute('data-collapsed'),
      active: root?.querySelector('a.prog[data-active="true"]')?.getAttribute('data-program') ?? null,
    }};
  }});
  if (expanded.flag !== 'false') throw new Error('expanding must restore the two-column layout');
  if (expanded.active !== 'density-a') {{
    throw new Error('the selection must survive the collapse round trip, got ' + expanded.active);
  }}
  ok('expanding restores the tree with the selection still highlighted');
}} finally {{
  await browser.close();
}}
console.log('BROWSER DENSITY PASS OK');
"###,
        launch_url = launch_url,
    )
}
// -- browser metrics pass (webui-overview-redesign 4.4) ---------------------

/// Real-browser pass for the metrics visualisation (webui-overview-redesign
/// 4.1–4.3): the detail page's metrics panel (four facts + the three 5-minute
/// trends + the four-window rate bars), the trend placeholder for a program
/// with no samples, the WS history/sample frames and `GET
/// /api/metrics/history`, and the proof that the display refresh interval
/// never coarsens the 1 Hz history cadence (webui-ui: 刷新频率控制 — 历史粒度
/// 不受节流影响).
fn browser_metrics_pass(bin: &Path, ws: &Workspace) -> Result<()> {
    step(
        "O. browser metrics: detail trend panel, trend placeholder, history endpoint + frames, refresh never coarsens history",
    );
    if !cfg!(unix) {
        // The log source is a sh loop (like the layout/density passes).
        println!("    (windows: the metrics log program needs sh; skipping the metrics pass)");
        return Ok(());
    }
    let dir = ws.root.join("metrics-app");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(DECLARATION_FILE);
    std::fs::write(
        &file,
        "[app]\n\n[program.metrics-log]\ncommand = 'sh'\nargs = ['-c', \"while true; do echo metrics-line; sleep 0.2; done\"]\nstartsecs = 0.2\n\n[program.metrics-idle]\ncommand = 'true'\nrestart = \"no\"\nstartsecs = 0.2\n",
    )?;
    cli(
        bin,
        ws,
        &["compose", file.to_str().unwrap(), "--name", "metrics"],
    )?;
    cli(bin, ws, &["apply", "metrics/all"])?;
    wait_running(ws, "metrics-log")?;
    let (launch, _token) = webui_launch_target(ws)?;
    let run = run_playwright_script(ws, "e2e-metrics.mjs", metrics_script(&launch));
    // Stop the log loop so later passes (bench) see no extra load.
    let _ = cli(bin, ws, &["stop", "metrics", "metrics-log"]);
    run
}

/// The script that browser_metrics_pass runs. Single braces: the launch URL is
/// substituted as text, not through `format!`.
fn metrics_script(launch_url: &str) -> String {
    let script = r###"// Generated by xtask e2e — webui-overview-redesign 4.1–4.4
// (detail metrics panel, 5-minute trends, four-window rate bars, trend
// placeholder, WS history/sample frames, REST history endpoint, and the proof
// that the display refresh interval never coarsens the history cadence).
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require(process.argv[2] + '/index.js');

const LAUNCH_URL = '__LAUNCH_URL__';
const ok = (m) => console.log('    ok: ' + m);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// WS message types (src/api.rs msg_type): 7 = METRICS_HISTORY, 8 = METRICS_SAMPLE.
const frames = { history: 0, sample: 0 };

const shell = () => document.querySelector('ak-app');
const detailRoot = () => shell()?.shadowRoot?.querySelector('ak-program-detail')?.shadowRoot;
const metricsCells = () => [...(detailRoot()?.querySelectorAll('.metrics > li') ?? [])];

const browser = await chromium.launch({ headless: true });
const page = await browser.newPage();
page.setDefaultTimeout(25_000);
page.on('websocket', (ws) => {
  ws.on('framereceived', (f) => {
    const payload = f.payload;
    if (!payload || typeof payload === 'string') return;
    const type = payload[0] & 0x7f;
    if (type === 7) frames.history += 1;
    else if (type === 8) frames.sample += 1;
  });
});

const waitFor = async (predicate, ms = 15_000) => {
  const started = Date.now();
  while (Date.now() - started < ms) {
    if (predicate()) return true;
    await sleep(100);
  }
  return false;
};

try {
  // 10s display refresh: the history must keep the daemon's 1 Hz cadence
  // (webui-ui: 刷新频率控制 — 历史粒度不受节流影响).
  await page.addInitScript(() => localStorage.setItem('ak.refresh_ms', '10000'));
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(LAUNCH_URL);
  await page.waitForFunction(
    () =>
      !!document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.bar'),
  );

  // -- 3.3 / 4.4: the WS channel carries the history + the sample frames ----
  if (!(await waitFor(() => frames.history >= 1))) {
    throw new Error('the console must receive a METRICS_HISTORY frame after the snapshot');
  }
  if (!(await waitFor(() => frames.sample >= 1))) {
    throw new Error('the console must keep receiving METRICS_SAMPLE frames');
  }
  ok('WS: one history frame after the snapshot, then one sample frame per tick');

  // -- 3.3: GET /api/metrics/history ---------------------------------------
  const api = await page.evaluate(async () => {
    const get = async (url) => {
      // Polled below, so never let the HTTP cache answer a stale window.
      const res = await fetch(url, { cache: 'no-store' });
      let body = null;
      try {
        body = await res.json();
      } catch {
        body = null;
      }
      return { status: res.status, body };
    };
    // The program was composed ~1s ago, so its first sampler point may land
    // after this page connected. Wait for the retained series to reach two
    // points (the contract under test) instead of assuming a tick already did
    // — the sampler cadence is the daemon's, not the browser's.
    const history = async () => {
      const deadline = Date.now() + 10_000;
      let last = await get('/api/metrics/history');
      while (Date.now() < deadline) {
        const series = (last.body?.programs ?? []).find((p) => p.name === 'metrics-log');
        if (series && series.ts.length >= 2) return last;
        await new Promise((r) => setTimeout(r, 250));
        last = await get('/api/metrics/history');
      }
      return last;
    };
    return {
      all: await history(),
      one: await get('/api/metrics/history?program=metrics-log'),
      ghost: await get('/api/metrics/history?program=ghost-program'),
    };
  });
  if (api.all.status !== 200) {
    throw new Error('GET /api/metrics/history must answer 200, got ' + api.all.status);
  }
  const historyDoc = api.all.body;
  if (!historyDoc || historyDoc.step_ms !== 1000) {
    throw new Error('history step_ms must be the 1s sampling period: ' + JSON.stringify(historyDoc?.step_ms));
  }
  const series = (historyDoc.programs ?? []).find((p) => p.name === 'metrics-log');
  if (!series || series.ts.length < 2) {
    throw new Error('history must carry the metrics-log series: ' + JSON.stringify(historyDoc.programs?.map?.((p) => p.name)));
  }
  if (series.ts.length !== series.cpu.length || series.log_ts.length !== series.out.length) {
    throw new Error('columnar series must stay aligned: ' + JSON.stringify(series));
  }
  if (api.one.status !== 200 || api.one.body.programs.length !== 1) {
    throw new Error('?program= must filter to one series: ' + JSON.stringify(api.one.body?.programs?.length));
  }
  if (api.one.body.programs[0].name !== 'metrics-log') {
    throw new Error('?program= must return the requested program, got ' + api.one.body.programs[0].name);
  }
  if (api.ghost.status !== 404) {
    throw new Error('an unknown program must 404, got ' + api.ghost.status);
  }
  ok('GET /api/metrics/history: 200 + 1s step, program filter, unknown program 404');

  // -- 4.2: the detail metrics panel ---------------------------------------
  const goto = async (path) => {
    await page.evaluate((p) => {
      history.pushState({}, '', p);
      window.dispatchEvent(new PopStateEvent('popstate'));
    }, path);
  };
  await goto('/app/metrics/program/metrics-log');
  await page.waitForFunction(() => {
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')?.shadowRoot;
    return (root?.querySelectorAll('.metrics > li')?.length ?? 0) === 7;
  });

  const readPanel = () =>
    page.evaluate(() => {
      const root = document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-program-detail')?.shadowRoot;
      const metrics = root?.querySelector('.metrics');
      const cells = [...(metrics?.querySelectorAll(':scope > li') ?? [])];
      const trend = (cell) => {
        const spark = cell?.querySelector('ak-sparkline');
        return {
          metric: cell?.getAttribute('data-metric') ?? null,
          empty: spark?.getAttribute('data-empty') ?? null,
          points: Number(spark?.getAttribute('data-points') ?? 0),
          span: Number(spark?.getAttribute('data-span-ms') ?? 0),
          paths: spark?.shadowRoot?.querySelectorAll('path.line')?.length ?? 0,
        };
      };
      const log = cells[6];
      const viewer = root?.querySelector('ak-log-viewer');
      return {
        cells: cells.length,
        facts: cells.slice(0, 4).map((c) => c.querySelector('.k')?.textContent?.trim() ?? ''),
        trends: cells.slice(4).map(trend),
        windows: [
          ...(log?.querySelector('ak-rate-bars')?.shadowRoot?.querySelectorAll('.window') ?? []),
        ].map((w) => w.getAttribute('data-window')),
        rateText: log?.querySelector('.rate-values')?.textContent ?? '',
        clipped: metrics ? metrics.scrollHeight > metrics.clientHeight + 1 : null,
        viewerHeight: viewer?.getBoundingClientRect().height ?? 0,
      };
    });

  const panel = await readPanel();
  if (panel.cells !== 7) throw new Error('the metrics panel must hold 7 cells, got ' + panel.cells);
  const wantFacts = ['PID', '运行时长', '退出 / 重启', '健康'];
  if (JSON.stringify(panel.facts) !== JSON.stringify(wantFacts)) {
    throw new Error('metrics panel facts must be ' + JSON.stringify(wantFacts) + ', got ' + JSON.stringify(panel.facts));
  }
  if (JSON.stringify(panel.trends.map((t) => t.metric)) !== JSON.stringify(['cpu', 'mem', 'log'])) {
    throw new Error('trend cells must be cpu / mem / log, got ' + JSON.stringify(panel.trends.map((t) => t.metric)));
  }
  for (const trend of panel.trends) {
    if (trend.empty !== 'false') {
      throw new Error('a running program must draw its trend, ' + trend.metric + ' is empty');
    }
    if (trend.points < 2 || trend.paths !== 1) {
      throw new Error('trend ' + trend.metric + ' must render one visible path: ' + JSON.stringify(trend));
    }
  }
  if (panel.trends[2].span < 1000) {
    throw new Error('the log trend must cover its own timestamps, span ' + panel.trends[2].span);
  }
  if (JSON.stringify(panel.windows) !== JSON.stringify(['1s', '10s', '1m', '5m'])) {
    throw new Error('four-window bars must be 1s / 10s / 1m / 5m, got ' + JSON.stringify(panel.windows));
  }
  if (!panel.rateText.includes('输出') || !panel.rateText.includes('错误')) {
    throw new Error('the log-rate cell must spell out both streams, got ' + JSON.stringify(panel.rateText));
  }
  if (panel.clipped !== false) {
    throw new Error('the metrics panel must not be clipped (webui-ui: 指标条不被压缩)');
  }
  if (panel.viewerHeight < 260) {
    throw new Error('the log viewer must keep the remaining height, got ' + panel.viewerHeight.toFixed(1));
  }
  ok(
    'detail: 7-cell metrics panel (facts + trends + four-window bars), whole panel visible, log viewer ' +
      panel.viewerHeight.toFixed(0) + 'px',
  );

  // -- 4.4: the 10s display refresh never coarsens the history -------------
  const cadence = panel.trends[0];
  const averageStep = cadence.points > 1 ? cadence.span / (cadence.points - 1) : 0;
  if (averageStep > 1_500) {
    throw new Error(
      'history cadence must stay at the daemon sampling period (~1000ms), got ' + averageStep.toFixed(0) + 'ms',
    );
  }
  await sleep(3_500);
  const later = await readPanel();
  if (later.trends[0].points < cadence.points + 2) {
    throw new Error(
      'the 10s display throttle must not stop the 1 Hz history: ' +
        cadence.points + ' → ' + later.trends[0].points,
    );
  }
  ok(
    'refresh 10s: history keeps ~' + averageStep.toFixed(0) + 'ms steps and grew ' +
      cadence.points + ' → ' + later.trends[0].points + ' points',
  );

  // -- 4.1: a program with no samples shows the placeholder ----------------
  await goto('/app/metrics/program/metrics-idle');
  await page.waitForFunction(() => {
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')?.shadowRoot;
    return (root?.querySelectorAll('.metrics > li')?.length ?? 0) === 7;
  });
  const idle = await page.evaluate(() => {
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-program-detail')?.shadowRoot;
    return [...(root?.querySelectorAll('.metrics ak-sparkline') ?? [])].map((s) => ({
      empty: s.getAttribute('data-empty'),
      paths: s.shadowRoot?.querySelectorAll('path.line')?.length ?? 0,
      text: s.shadowRoot?.textContent?.trim() ?? '',
    }));
  });
  if (idle.length !== 3) throw new Error('the idle program must still render three trends');
  for (const spark of idle) {
    if (spark.empty !== 'true') throw new Error('a program with no samples must show the placeholder');
    if (spark.paths !== 0) throw new Error('the placeholder must not draw a zero line');
    if (!spark.text.includes('无历史')) throw new Error('the placeholder must say 无历史, got ' + spark.text);
  }
  ok('a program with no samples shows 无历史 in all three trends, never a zero line');

  // -- 4.3: the overview bar carries the system trend ----------------------
  await goto('/');
  await page.waitForFunction(
    () =>
      !!document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.item.cpu ak-sparkline'),
  );
  const bar = await page.evaluate(() => {
    const root = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-overview-bar')?.shadowRoot;
    const cpu = root?.querySelector('.item.cpu ak-sparkline');
    const mem = root?.querySelector('.item.mem ak-sparkline');
    return {
      cpuEmpty: cpu?.getAttribute('data-empty') ?? null,
      cpuPoints: Number(cpu?.getAttribute('data-points') ?? 0),
      memEmpty: mem?.getAttribute('data-empty') ?? null,
      text: root?.querySelector('.bar')?.textContent ?? '',
    };
  });
  if (bar.cpuEmpty !== 'false' || bar.memEmpty !== 'false') {
    throw new Error('the overview bar must draw the system trends: ' + JSON.stringify(bar));
  }
  if (bar.cpuPoints < 2) throw new Error('the system trend must have points, got ' + bar.cpuPoints);
  if (!bar.text.includes('系统 CPU') || !bar.text.includes('系统内存')) {
    throw new Error('the bar must keep the readable system values');
  }
  ok('overview bar: system CPU / memory trend drawn from the retained history');
} finally {
  await browser.close();
}
console.log('BROWSER METRICS PASS OK');
"###;
    script.replace("__LAUNCH_URL__", launch_url)
}

/// The browser script asserts the webui-ui spec scenarios. Node-side asserts
/// print `ok:` lines; failures throw and exit non-zero.
fn browser_script(
    ws: &Workspace,
    launch_url: &str,
    token_literal: &str,
    action_out_js: &str,
) -> String {
    // app-id-name-desc ⑩: the metadata browser_pass installs on alpha.
    let alpha_name = "alpha";
    let alpha_desc_first = "面向顾客的 Web 前端";
    format!(
        r###"// Generated by xtask e2e — drives the embedded console UI.
import {{ createRequire }} from 'node:module';
const require = createRequire(import.meta.url);
const {{ chromium }} = require(process.argv[2] + '/index.js');

// LAUNCH_URL is what `ak webui` would open: the auto token rides in
// ?token=. URL stays token-free for later same-session navigation.
const LAUNCH_URL = '{launch_url}';
const TOKEN = {token_literal};
const URL = 'http://127.0.0.1:{webui}/';
const ALPHA_CFG = '{alpha}';
// The file the failing custom action writes (refine-webui-visual-actions 6.1).
const ACTION_OUT = '{action_out}';
const ALPHA_NAME = '{alpha_name}';
const ALPHA_DESC_FIRST = '{alpha_desc_first}';
const ok = (m) => console.log('    ok: ' + m);

// The overview bar and app view live in shadow roots; pierce with a helper.
const pierce = (el, sel) => el.shadowRoot?.querySelector(sel);

const browser = await chromium.launch({{ headless: true }});
const page = await browser.newPage();
page.setDefaultTimeout(10_000);
// A native-dialog tripwire for the whole run (webui-ui: 确认不依赖系统弹窗).
// Without a listener Playwright auto-dismisses a dialog, so a regression back
// to window.confirm/alert/prompt would silently read as "the user cancelled"
// and every "zero requests" assertion around it would still pass.
let nativeDialogs = 0;
const onNativeDialog = async (d) => {{ nativeDialogs++; await d.dismiss(); }};
page.on('dialog', onNativeDialog);
// Uncaught page exceptions would otherwise read as a silent "the menu never
// opened"; print them so a failure names the real cause.
page.on('pageerror', (err) => console.log('    !! page error: ' + err.message));
await page.setViewportSize({{ width: 1440, height: 900 }});
try {{
  await page.goto(LAUNCH_URL);
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  // add-webui-launch-command 7.2: the launch token is a one-shot bootstrap
  // channel. The SPA exchanges it for a session cookie, strips it from the
  // address bar/history entry and persists it for silent renewal.
  if (TOKEN) {{
    await page.waitForFunction((t) => localStorage.getItem('ak.webui.token') === t, TOKEN);
    const addr = page.url();
    if (addr.includes('token=') || addr.includes(TOKEN)) {{
      throw new Error('the bootstrap token must leave the address bar: ' + addr);
    }}
    ok('?token= exchanged: address bar clean and localStorage holds ak.webui.token');
  }}
  // No pending initially: the badge must not exist.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    return bar && !bar.shadowRoot.querySelector('.pending');
  }});
  ok('console loads with no pending badge');

  // Brand identity: the visible logo mark reads `ak` (branding spec) at the
  // 34px brand size the tightened brand block asks for (brand-info-popup D3).
  const mark = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const el = app?.shadowRoot?.querySelector('.brand .mark');
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {{ text: el.textContent?.trim() ?? '', width: r.width, height: r.height }};
  }});
  if (!mark) throw new Error('the brand mark is missing');
  if (mark.text !== 'ak') throw new Error('brand mark should read ak, got ' + JSON.stringify(mark));
  if (Math.abs(mark.width - 34) > 1 || Math.abs(mark.height - 34) > 1) {{
    throw new Error('the brand mark must be 34px square: ' + JSON.stringify(mark));
  }}
  ok('brand mark reads ak at 34px');

  // -- show-build-version: brand version slot + about dialog --------------
  // The slot under the brand name carries the daemon's projected version. A
  // real double-click opens the about dialog and Esc closes it, handing focus
  // back to the slot. Values are cross-checked against the same REST
  // projection the UI consumes, so nothing here hard-codes a fixture.
  const projection = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    if (!res.ok) throw new Error('/api/overview answered ' + res.status);
    return res.json();
  }});
  const slot = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const el = app?.shadowRoot?.querySelector('.brand-block button.version');
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {{
      text: el.textContent?.trim() ?? '',
      popup: el.getAttribute('aria-haspopup'),
      visible: r.width > 0 && r.height > 0,
      fontSize: parseFloat(getComputedStyle(el).fontSize),
      x: r.left + r.width / 2,
      y: r.top + r.height / 2,
    }};
  }});
  if (!slot) throw new Error('brand version slot missing under the app name');
  if (!/^v\d/.test(slot.text)) {{
    throw new Error('version slot should read v<version>, got ' + JSON.stringify(slot.text));
  }}
  if (!slot.visible) throw new Error('version slot is not visible at 1440');
  if (slot.popup !== 'dialog') throw new Error('version slot must advertise aria-haspopup=dialog');
  // The 2xs step (11px) is the metadata size reserved for this slot.
  if (Math.abs(slot.fontSize - 11) > 0.5) {{
    throw new Error('the version slot must use the 11px metadata step, got ' + slot.fontSize);
  }}
  ok('version slot reads ' + slot.text + ' at 11px and advertises a dialog');

  const urlBeforeDialog = page.url();
  await page.mouse.dblclick(slot.x, slot.y);
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const host = app?.shadowRoot?.querySelector('ak-info-dialog');
    return !!host?.shadowRoot?.querySelector('dialog[open]');
  }});
  const about = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dlg = app?.shadowRoot
      ?.querySelector('ak-info-dialog')
      ?.shadowRoot?.querySelector('dialog');
    const rows = {{}};
    for (const dl of dlg?.querySelectorAll('dl') ?? []) {{
      const dts = [...dl.querySelectorAll('dt')];
      const dds = [...dl.querySelectorAll('dd')];
      dts.forEach((dt, i) => {{
        rows[dt.textContent.trim()] = {{
          value: dds[i]?.textContent?.trim() ?? '',
          title: dds[i]?.getAttribute('title') ?? '',
        }};
      }});
    }}
    return {{
      open: !!dlg?.open,
      modal: !!dlg?.matches(':modal'),
      rows,
      url: location.href,
    }};
  }});
  if (!about.open) throw new Error('double-click must open the about dialog');
  if (!about.modal) throw new Error('the about dialog must be modal');
  if (about.url !== urlBeforeDialog) throw new Error('opening the dialog must not navigate');
  for (const label of [
    '版本',
    'git 提交',
    '构建时间',
    '目标平台',
    'Rust 版本',
    '控制端点',
    '配置来源',
    '运行时长',
    '应用 / 程序',
  ]) {{
    if (!(label in about.rows)) throw new Error('about dialog is missing the "' + label + '" row');
    if (about.rows[label].value === '') throw new Error('about row "' + label + '" is blank');
  }}
  const built = projection.daemon.build;
  const projected = projection.daemon;
  if (about.rows['版本'].value !== projected.version) {{
    throw new Error(
      'version row should show ' + projected.version + ', got ' + about.rows['版本'].value,
    );
  }}
  for (const [label, key] of [
    ['git 提交', 'git_commit'],
    ['目标平台', 'target'],
    ['Rust 版本', 'rustc'],
  ]) {{
    const seen = about.rows[label].value;
    if (seen !== built[key]) {{
      throw new Error(
        label + ' should show ' + JSON.stringify(built[key]) + ', got ' + JSON.stringify(seen),
      );
    }}
  }}
  // Build time renders in local time; the raw RFC 3339 stays on the tooltip.
  if (built.built_at !== 'unknown' && about.rows['构建时间'].title !== built.built_at) {{
    throw new Error('build time tooltip should keep the raw ' + built.built_at);
  }}
  if (built.git_commit !== 'unknown' && !/^[0-9a-f]{{7,12}}(-dirty)?$/.test(built.git_commit)) {{
    throw new Error('git commit should be a short hash: ' + built.git_commit);
  }}
  if (about.rows['控制端点'].value !== projected.socket) {{
    throw new Error('the dialog should name the control endpoint ' + projected.socket);
  }}
  if (about.rows['应用 / 程序'].value !== projected.apps + ' / ' + projection.programs.length) {{
    throw new Error(
      'app/program counts should match the projection, got ' + about.rows['应用 / 程序'].value,
    );
  }}
  ok('about dialog shows git ' + built.git_commit + ' on ' + built.target + ' plus runtime facts');

  await page.keyboard.press('Escape');
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    return !app?.shadowRoot?.querySelector('ak-info-dialog');
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    return !!app?.shadowRoot?.activeElement?.classList?.contains('version');
  }});
  ok('Escape closes the dialog and returns focus to the version slot');

  // The keyboard path opens it exactly once (Enter must not also fire the
  // synthesised click a bare button would produce), and the narrow layout
  // hides the slot without leaving an empty gap in the brand row.
  const focusable = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const el = app?.shadowRoot?.querySelector('.brand-block button.version');
    el?.focus();
    return !!el?.matches(':focus');
  }});
  if (!focusable) throw new Error('the version slot is not keyboard focusable');
  // A real Enter keypress: the handler must open the dialog and its
  // preventDefault must suppress the synthesised click, or the shell would
  // see two opens (and could toggle itself shut).
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    return app?.shadowRoot?.querySelectorAll('ak-info-dialog').length === 1;
  }});
  ok('Enter on the focused version slot opens exactly one dialog');
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    return !app?.shadowRoot?.querySelector('ak-info-dialog');
  }});

  const wideBrand = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const root = app?.shadowRoot;
    const b = (el) => {{
      const r = el.getBoundingClientRect();
      return {{ left: r.left, right: r.right, top: r.top, bottom: r.bottom, height: r.height }};
    }};
    return {{
      brand: b(root?.querySelector('.brand')),
      name: b(root?.querySelector('.brand .name')),
      slot: b(root?.querySelector('.version')),
    }};
  }});
  // The slot sits under the app name inside the same text column and shares
  // its left edge (brand-info-popup D3: mark + text column, no offset
  // arithmetic), so it reads as part of the name, not as part of the mark.
  if (wideBrand.slot.top < wideBrand.name.bottom - 1) {{
    throw new Error('the version slot must sit below the app name: ' + JSON.stringify(wideBrand));
  }}
  if (Math.abs(wideBrand.slot.left - wideBrand.name.left) > 1) {{
    throw new Error(
      'the version slot must align with the app name: ' +
        wideBrand.slot.left +
        ' vs ' +
        wideBrand.name.left,
    );
  }}

  await page.setViewportSize({{ width: 720, height: 800 }});
  await new Promise((r) => setTimeout(r, 150));
  const narrow = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const brand = app?.shadowRoot?.querySelector('.brand');
    const slot = app?.shadowRoot?.querySelector('.version');
    const r = slot?.getBoundingClientRect();
    return {{
      hidden: !!slot && getComputedStyle(slot).display === 'none',
      slotHeight: r?.height ?? 0,
      brandHeight: brand?.getBoundingClientRect().height ?? 0,
    }};
  }});
  if (!narrow.hidden || narrow.slotHeight > 0) {{
    throw new Error('the version slot must hide at 720px: ' + JSON.stringify(narrow));
  }}
  if (wideBrand.brand.height > 0 && Math.abs(narrow.brandHeight - wideBrand.brand.height) > 1) {{
    throw new Error(
      'hiding the version slot must not resize the brand row: ' +
        wideBrand.brand.height +
        ' vs ' +
        narrow.brandHeight,
    );
  }}
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await new Promise((r) => setTimeout(r, 150));
  ok('version slot sits under the app name, is keyboard-operable, hides at 720px');

  // -- webui-visual-system: one content column, overflow, status, long names --
  const near = (a, b, label) => {{
    if (!Number.isFinite(a) || !Number.isFinite(b) || Math.abs(a - b) > 1) {{
      throw new Error(label + ' differs by more than 1px: ' + a + ' vs ' + b);
    }}
  }};

  // Wait for the global program table (the dashboard groups one per app).
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    const tables = [...(dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? [])];
    return tables.length > 0 &&
      tables.every((t) => (t.shadowRoot?.querySelectorAll('tbody tr[data-program]')?.length ?? 0) > 0);
  }});

  // 1440: the daemon bar and the routed content share the same content column.
  const geom = await page.evaluate(() => {{
    const b = (el) => {{
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {{ left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height }};
    }};
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    const card = dash?.shadowRoot?.querySelector('ak-app-card');
    return {{
      bar: b(app?.shadowRoot?.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.bar')),
      title: b(dash?.shadowRoot?.querySelector('.page-title')),
      panel: b(card?.shadowRoot?.querySelector('.card')),
      view: b(dash),
      contentRight: dash ? dash.getBoundingClientRect().left + dash.clientWidth : null,
      outlet: b(app?.shadowRoot?.querySelector('.outlet')),
    }};
  }});
  if (!geom.bar || !geom.title || !geom.panel || !geom.outlet || geom.contentRight === null) {{
    throw new Error('dashboard geometry hooks missing: ' + JSON.stringify(geom));
  }}
  near(geom.bar.left, geom.title.left, '1440 bar/dashboard title left edge');
  near(geom.bar.left, geom.panel.left, '1440 bar/table left edge');
  near(geom.bar.left, geom.view.left, '1440 bar/dashboard view left edge');
  near(geom.bar.right, geom.contentRight, '1440 bar/dashboard content right edge');
  near(geom.panel.right, geom.contentRight, '1440 table/content right edge');
  if (geom.title.top <= geom.bar.bottom) {{
    throw new Error('routed view must start below the overview bar');
  }}
  ok('1440: overview bar and content share one column (≤1px)');

  // Every table row carries a real, visible Chinese status badge (the old
  // blank/English status column is the regression this guards).
  const statusRows = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    const out = [];
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        const badge = tr.querySelector('td.status ak-status-badge');
        const pill = badge?.shadowRoot?.querySelector('.badge');
        const r = pill?.getBoundingClientRect();
        out.push({{
          app: tr.getAttribute('data-app'),
          program: tr.getAttribute('data-program'),
          state: tr.getAttribute('data-status'),
          word: badge?.shadowRoot?.querySelector('.label')?.textContent?.trim() ?? '',
          visible: !!r && r.width > 0 && r.height > 0,
        }});
      }}
    }}
    return out;
  }});
  const WORDS = {{
    running: '运行中',
    starting: '启动中',
    stopping: '停止中',
    backoff: '退避中',
    exited: '已退出',
    stopped: '已停止',
    fatal: '故障',
  }};
  if (statusRows.length === 0) throw new Error('dashboard rendered no program rows');
  for (const row of statusRows) {{
    if (!row.visible || row.word === '') {{
      throw new Error('blank status cell for ' + row.app + '.' + row.program + ' (' + row.state + ')');
    }}
    if (WORDS[row.state] && row.word !== WORDS[row.state]) {{
      throw new Error(
        'status word for ' + row.state + ' should be ' + WORDS[row.state] + ', got ' + row.word,
      );
    }}
  }}
  ok('status column renders a visible Chinese badge on every row (' + statusRows.length + ')');

  // Sidebar: neutral program names, a 6px status dot and the state word in
  // the accessible name (colour is never the only channel).
  const tree = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    const nodes = [...(tree?.shadowRoot?.querySelectorAll('a.prog') ?? [])];
    return nodes.map((a) => {{
      const dot = a.querySelector('.dot');
      const r = dot?.getBoundingClientRect();
      return {{
        state: a.getAttribute('data-state'),
        color: getComputedStyle(a).color,
        active: a.getAttribute('data-active') === 'true',
        label: a.getAttribute('aria-label') ?? '',
        dot: !!r && r.width >= 5 && r.width <= 7,
      }};
    }});
  }});
  if (tree.length === 0) throw new Error('sidebar tree lists no programs');
  const neutral = [...new Set(tree.filter((n) => !n.active).map((n) => n.color))];
  if (neutral.length > 1) {{
    throw new Error('program names must stay neutral across states, saw ' + neutral.join(' / '));
  }}
  for (const node of tree) {{
    if (!node.dot) throw new Error('tree row lost its 6px status dot: ' + node.label);
    if (!node.label) throw new Error('tree row needs an accessible name carrying the state word');
  }}
  ok('sidebar: neutral names + 6px status dots + state words in accessible names');

  // Long app names: same row height as a short one, ellipsized, count fixed.
  const longName = await page.evaluate(() => {{
    const b = (el) => {{
      const r = el.getBoundingClientRect();
      return {{ left: r.left, right: r.right, height: r.height, width: r.width }};
    }};
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    const links = [...(tree?.shadowRoot?.querySelectorAll('.app-link') ?? [])];
    if (links.length === 0) throw new Error('no app link to measure');
    const short = links[0];
    const target = links[links.length - 1];
    const shortHeight = b(short).height;
    const name = target.querySelector('.name');
    const count = target.querySelector('.count');
    if (!name || !count) throw new Error('app link lost its .name/.count slots');
    const original = name.textContent;
    name.textContent = 'app-with-a-name-far-longer-than-the-sidebar-rail-allows-' + 'x'.repeat(40);
    const longHeight = b(target).height;
    const ellipsis = name.scrollWidth > name.clientWidth + 1;
    const lineHeight = parseFloat(getComputedStyle(name).lineHeight);
    const wrapped = !Number.isFinite(lineHeight) || b(name).height > lineHeight + 1;
    const countStable = b(count).left >= b(name).right - 1;
    name.textContent = original;
    return {{ shortHeight, longHeight, ellipsis, wrapped, countStable, title: target.getAttribute('title') }};
  }});
  near(longName.shortHeight, longName.longHeight, 'long app name row height');
  if (!longName.ellipsis) throw new Error('long app name must truncate with an ellipsis');
  if (longName.wrapped) throw new Error('long app name wrapped onto a second line');
  if (!longName.countStable) throw new Error('long app name pushed the program count out of its slot');
  if (!longName.title) throw new Error('app link must keep the full name in title');
  ok('long app name stays one line, ellipsized, row height unchanged');

  // app-id-name-desc ⑩: the sidebar and the app overview label apps with the
  // app name (identity) and carry the desc in the hover hint.
  const labelTree = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    const link = [...(tree?.shadowRoot?.querySelectorAll('a.app-link') ?? [])].find((a) =>
      a.getAttribute('href')?.includes('/app/alpha'),
    );
    if (!link) throw new Error('alpha app link missing from the sidebar');
    return {{
      name: link.querySelector('.name')?.textContent?.trim() ?? '',
      id: link.querySelector('.id')?.textContent?.trim() ?? null,
      href: link.getAttribute('href'),
      title: link.getAttribute('title') ?? '',
      aria: link.getAttribute('aria-label') ?? '',
    }};
  }});
  if (labelTree.name !== ALPHA_NAME) {{
    throw new Error(
      'sidebar label should be the app name, got ' + JSON.stringify(labelTree.name),
    );
  }}
  if (labelTree.id !== null) {{
    throw new Error(
      'the sidebar must not render a secondary id label, got ' + JSON.stringify(labelTree.id),
    );
  }}
  if (labelTree.href !== '/app/alpha') {{
    throw new Error('sidebar link must address the app name, got ' + JSON.stringify(labelTree.href));
  }}
  if (
    !labelTree.title.includes(ALPHA_NAME) ||
    !labelTree.title.includes(ALPHA_DESC_FIRST)
  ) {{
    throw new Error(
      'sidebar title should carry the app name and the desc, got ' + JSON.stringify(labelTree.title),
    );
  }}
  if (!labelTree.aria.includes('alpha')) {{
    throw new Error(
      'sidebar accessible name should include the app name, got ' + JSON.stringify(labelTree.aria),
    );
  }}
  ok('sidebar: app name labels the link and the desc rides the hover hint');

  // Open the app overview from the tree; the route is the app name.
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    [...(tree?.shadowRoot?.querySelectorAll('a.app-link') ?? [])]
      .find((a) => a.getAttribute('href')?.includes('/app/alpha'))
      ?.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    return view?.shadowRoot?.querySelector('h1.page-title')?.textContent?.trim() === '{alpha_name}';
  }});
  const overviewHead = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    const desc = view?.shadowRoot?.querySelector('.page-desc');
    return {{
      title: view?.shadowRoot?.querySelector('h1.page-title')?.textContent?.trim() ?? '',
      id: view?.shadowRoot?.querySelector('.app-id')?.textContent?.trim() ?? null,
      titleAttr: view?.shadowRoot?.querySelector('h1.page-title')?.getAttribute('title') ?? '',
      desc: desc?.textContent ?? '',
      whiteSpace: desc ? getComputedStyle(desc).whiteSpace : null,
      route: location.pathname + location.hash,
    }};
  }});
  if (overviewHead.title !== ALPHA_NAME) {{
    throw new Error(
      'overview title should be the app name, got ' + JSON.stringify(overviewHead.title),
    );
  }}
  if (overviewHead.id !== null) {{
    throw new Error(
      'the overview must not render a secondary id label, got ' + JSON.stringify(overviewHead.id),
    );
  }}
  if (!overviewHead.titleAttr.includes(ALPHA_DESC_FIRST)) {{
    throw new Error(
      'the overview title hover should carry the desc, got ' + JSON.stringify(overviewHead.titleAttr),
    );
  }}
  if (!overviewHead.desc.includes(ALPHA_DESC_FIRST) || !overviewHead.desc.includes('第二行说明')) {{
    throw new Error('overview should show the full desc, got ' + JSON.stringify(overviewHead.desc));
  }}
  if (overviewHead.whiteSpace !== 'pre-wrap') {{
    throw new Error(
      'the desc line breaks must be preserved (pre-wrap), got ' + overviewHead.whiteSpace,
    );
  }}
  if (!overviewHead.route.includes('/app/alpha')) {{
    throw new Error('the route must stay the app name, got ' + overviewHead.route);
  }}
  ok('app overview: app-name title + desc hover, full pre-wrap desc, name-based route');

  // Back to the dashboard for the remaining dashboard-level scenarios.
  await page.goto(URL);
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    return !!dash?.shadowRoot?.querySelector('ak-program-table');
  }});

  // Row quick actions: a single ⋯ trigger, hidden at rest, revealed by
  // hover/focus, never shifting another column (webui-ui: 列表行快捷操作).
  // The trigger opens the shared action menu; destructive stop/restart
  // confirm inline inside that menu (webui-ui: 程序操作菜单).
  const row = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    // Resolve the two colour steps to rgb so the comparison is exact.
    const probe = document.createElement('span');
    document.body.appendChild(probe);
    probe.style.color = 'var(--ak-text-dim)';
    const dim = getComputedStyle(probe).color;
    probe.style.color = 'var(--ak-text)';
    const strong = getComputedStyle(probe).color;
    probe.remove();
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        if (tr.getAttribute('data-status') !== 'running') continue;
        const ops = tr.querySelector('td.ops .row-actions');
        const trigger = tr.querySelector('td.ops .op-trigger');
        const num = tr.querySelector('td.num');
        if (!ops || !trigger || !num) continue;
        const r = tr.getBoundingClientRect();
        return {{
          x: r.left + r.width / 2,
          y: r.top + r.height / 2,
          app: tr.getAttribute('data-app'),
          program: tr.getAttribute('data-program'),
          opacity: getComputedStyle(ops).opacity,
          color: getComputedStyle(trigger).color,
          dim,
          strong,
          numLeft: num.getBoundingClientRect().left,
        }};
      }}
    }}
    return null;
  }});
  if (!row) throw new Error('dashboard has no running row with an action trigger');
  // refine-webui-visual-actions 4.5 / fix-webui-detail-and-bar-layout 5.1:
  // the ⋯ trigger is resident; its weakened rest state is a colour step (dim),
  // never a translucent glyph, and hover/focus strengthen it to the regular
  // text colour without shifting another column.
  if (row.opacity !== '1') {{
    throw new Error('the row action trigger must never be weakened by opacity, got ' + row.opacity);
  }}
  if (row.color !== row.dim) {{
    throw new Error(
      'the resident ⋯ must rest on the dim step, got ' + row.color + ' want ' + row.dim,
    );
  }}
  // The row whose trigger currently paints the strengthened colour (rgb).
  const strengthened = (want) => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        const trigger = tr.querySelector('td.ops .op-trigger');
        const num = tr.querySelector('td.num');
        if (!trigger || !num) continue;
        if (getComputedStyle(trigger).color !== want) continue;
        return {{
          numLeft: num.getBoundingClientRect().left,
          opacity: getComputedStyle(tr.querySelector('td.ops .row-actions')).opacity,
        }};
      }}
    }}
    return null;
  }};
  await page.mouse.move(row.x, row.y);
  await page.waitForFunction(
    (want) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          const trigger = tr.querySelector('td.ops .op-trigger');
          if (trigger && getComputedStyle(trigger).color === want) return true;
        }}
      }}
      return false;
    }},
    row.strong,
  );
  const hovered = await page.evaluate(strengthened, row.strong);
  if (!hovered) throw new Error('hover did not strengthen the row trigger');
  near(row.numLeft, hovered.numLeft, 'hover must not move the numeric columns');
  ok('hover strengthens the ⋯ trigger (dim → text colour) without shifting other columns');

  // Focus (keyboard path) runs the same colour step after the pointer leaves.
  await page.mouse.move(1, 1);
  await page.waitForFunction(
    (dim) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          const trigger = tr.querySelector('td.ops .op-trigger');
          if (trigger && getComputedStyle(trigger).color !== dim) return false;
        }}
      }}
      return true;
    }},
    row.dim,
  );
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        const trigger = tr.querySelector('td.ops .op-trigger');
        if (trigger) {{
          trigger.focus();
          return;
        }}
      }}
    }}
  }});
  await page.waitForFunction(
    (want) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          const trigger = tr.querySelector('td.ops .op-trigger');
          if (trigger?.matches(':focus') && getComputedStyle(trigger).color === want) return true;
        }}
      }}
      return false;
    }},
    row.strong,
  );
  const focusReveal = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
        const trigger = tr.querySelector('td.ops .op-trigger');
        if (!trigger?.matches(':focus')) continue;
        const ops = tr.querySelector('td.ops .row-actions');
        return {{
          focused: true,
          opacity: getComputedStyle(ops).opacity,
          color: getComputedStyle(trigger).color,
        }};
      }}
    }}
    return null;
  }});
  if (!focusReveal || !focusReveal.focused || focusReveal.opacity !== '1') {{
    throw new Error('keyboard focus must strengthen the row trigger: ' + JSON.stringify(focusReveal));
  }}
  ok('keyboard focus strengthens the row trigger (:focus-within)');

  // -- the shared action menu (⋯ and right-click open the same one) ---------
  let stopRequests = 0;
  const countStop = (r) => {{
    if (r.url().includes('/api/programs/') && r.url().endsWith('/stop')) stopRequests++;
  }};
  page.on('request', countStop);
  const beforeUrl = page.url();

  // Helpers over the per-table ak-action-menu shadow roots.
  const menuOpenWait = () =>
    page.waitForFunction(() => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        const menu = table.shadowRoot?.querySelector('ak-action-menu');
        if (menu?.overlayRoot?.querySelector('.overlay[role="menu"]')) return true;
      }}
      return false;
    }});
  const menuGoneWait = () =>
    page.waitForFunction(() => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        const menu = table.shadowRoot?.querySelector('ak-action-menu');
        if (menu?.overlayRoot?.querySelector('.overlay')) return false;
      }}
      return true;
    }});
  const menuInfo = async () =>
    page.evaluate(() => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        const menu = table.shadowRoot?.querySelector('ak-action-menu');
        const overlay = menu?.overlayRoot?.querySelector('.overlay[role="menu"]');
        if (overlay) {{
          return {{
            kinds: [...menu.overlayRoot.querySelectorAll('.menu-item[data-kind]')].map(
              (b) => b.dataset.kind,
            ),
            program: menu.overlayRoot.querySelector('.menu-item[data-kind]')?.dataset.program ?? '',
            accessible: menu.overlayRoot.querySelector('.menu-item[data-kind]')?.getAttribute('aria-label') ?? '',
          }};
        }}
      }}
      return null;
    }});

  // ⋯ path: menu matches the running state, bound to that row's program.
  await page.evaluate(
    ([appName, program]) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          if (
            tr.getAttribute('data-program') !== program ||
            tr.getAttribute('data-app') !== appName
          ) {{
            continue;
          }}
          const trigger = tr.querySelector('td.ops .op-trigger');
          if (trigger) {{
            trigger.click();
            return;
          }}
        }}
      }}
    }},
    [row.app, row.program],
  );
  await menuOpenWait();
  const viaDots = await menuInfo();
  if (!viaDots) throw new Error('the action menu did not open from the ⋯ trigger');
  if (viaDots.program !== row.program) {{
    throw new Error('the menu must be bound to the row program, got ' + viaDots.program);
  }}
  if (JSON.stringify(viaDots.kinds) !== JSON.stringify(['stop', 'restart'])) {{
    throw new Error(
      'a running program offers stop + restart, got ' + JSON.stringify(viaDots.kinds),
    );
  }}
  if (!viaDots.accessible || !viaDots.accessible.includes(row.program)) {{
    throw new Error('menu items need accessible names naming the program: ' + viaDots.accessible);
  }}
  ok('⋯ opens the shared menu: stop/restart for a running program, names carry the program');

  // Escape closes it, nothing is sent, and focus returns to the trigger.
  await page.keyboard.press('Escape');
  await menuGoneWait();
  // The dashboard may hold several tables whose earlier rows are not running
  // (the CLI passes stopped things); the trigger to check is the one this
  // menu was opened from — the row's own (app, program).
  const focusBack = await page.evaluate(
    ([appName, program]) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          if (
            tr.getAttribute('data-program') !== program ||
            tr.getAttribute('data-app') !== appName
          ) {{
            continue;
          }}
          const trigger = tr.querySelector('td.ops .op-trigger');
          if (trigger) return trigger.matches(':focus');
        }}
      }}
      return false;
    }},
    [row.app, row.program],
  );
  if (!focusBack) throw new Error('Escape must hand focus back to the ⋯ trigger');
  if (stopRequests !== 0) {{
    throw new Error('an Escape-closed menu must not POST, saw ' + stopRequests);
  }}
  ok('Escape closes the menu with no request and focus returns to the trigger');

  // Right-click path: the SAME menu, same items (one component per table).
  // Re-resolve the row centre first: the previous step focuses the row's
  // trigger, which may scroll the dashboard view, and a stale viewport point
  // would land on a different row (or miss the table entirely).
  const rowPoint = await page.evaluate(
    ([appName, program]) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
          if (
            tr.getAttribute('data-program') !== program ||
            tr.getAttribute('data-app') !== appName
          ) {{
            continue;
          }}
          const r = tr.getBoundingClientRect();
          return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }};
        }}
      }}
      return null;
    }},
    [row.app, row.program],
  );
  if (!rowPoint) throw new Error('the running row disappeared from the dashboard');
  await page.mouse.click(rowPoint.x, rowPoint.y, {{ button: 'right' }});
  await menuOpenWait();
  const viaRightClick = await menuInfo();
  if (!viaRightClick || JSON.stringify(viaRightClick.kinds) !== JSON.stringify(['stop', 'restart'])) {{
    throw new Error('right-click must open the same running-state menu');
  }}
  if (page.url() !== beforeUrl) {{
    throw new Error('opening the menu must not navigate');
  }}
  ok('right-click on the row opens the same menu');

  // Inline confirm: stop → the overlay mutates into the confirm step (program
  // name + red confirm button) → cancel keeps everything untouched.
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      const menu = table.shadowRoot?.querySelector('ak-action-menu');
      const item = menu?.overlayRoot?.querySelector('.menu-item[data-kind="stop"]');
      if (item) {{
        item.click();
        return;
      }}
    }}
  }});
  await page.waitForFunction(
    (program) => {{
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
        const menu = table.shadowRoot?.querySelector('ak-action-menu');
        const confirm = menu?.overlayRoot?.querySelector('.confirm-action[data-kind="stop"]');
        if (confirm && menu.overlayRoot.textContent.includes(program)) return true;
      }}
      return false;
    }},
    row.program,
  );
  ok('stop morphs the same overlay into an inline confirm naming the program');
  await page.keyboard.press('Escape'); // confirming → open (zero side effects)
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      const menu = table.shadowRoot?.querySelector('ak-action-menu');
      if (menu?.overlayRoot?.querySelector('.overlay[role="menu"]')) return true;
    }}
    return false;
  }});
  await page.keyboard.press('Escape'); // open → closed
  await menuGoneWait();
  if (stopRequests !== 0) {{
    throw new Error('a cancelled inline confirm must not POST, saw ' + stopRequests);
  }}
  if (page.url() !== beforeUrl) {{
    throw new Error('a cancelled inline confirm must not navigate');
  }}
  page.removeListener('request', countStop);
  ok('inline confirm cancels with no request and no navigation');

  // 1024 / 820: the page itself never scrolls sideways; the wide table
  // scrolls inside its own container.
  const assertNoPageOverflow = async (label) => {{
    const o = await page.evaluate(() => {{
      const b = (el) => {{
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return {{ left: r.left, right: r.right, width: r.width }};
      }};
      const app = document.querySelector('ak-app');
      const dash = app?.shadowRoot?.querySelector('ak-dashboard');
      const table = dash?.shadowRoot
        ?.querySelector('ak-app-card')
        ?.querySelector('ak-program-table');
      const scroller = table?.shadowRoot?.querySelector('.table-scroll');
      return {{
        docScroll: document.documentElement.scrollWidth,
        docClient: document.documentElement.clientWidth,
        bodyScroll: document.body.scrollWidth,
        inner: window.innerWidth,
        scroller: b(scroller),
        scrollsInside: !!scroller && scroller.scrollWidth > scroller.clientWidth,
      }};
    }});
    if (o.docScroll > o.docClient + 1 || o.bodyScroll > o.inner + 1) {{
      throw new Error(label + ': page gained a horizontal scrollbar ' + JSON.stringify(o));
    }}
    if (o.scroller && (o.scroller.left < -1 || o.scroller.right > o.inner + 1)) {{
      throw new Error(label + ': table container leaves the viewport ' + JSON.stringify(o));
    }}
    return o;
  }};
  for (const width of [1024, 820]) {{
    await page.setViewportSize({{ width, height: 800 }});
    await new Promise((r) => setTimeout(r, 150));
    const o = await assertNoPageOverflow(width + 'px');
    ok(
      width +
        'px: no page-level horizontal scroll (table scrolls inside its container: ' +
        o.scrollsInside +
        ')',
    );
  }}

  // 5.5: at 820px the overview bar folds into two rows; every metric value
  // stays whole (no ellipsis, no clip) and the refresh control stays visible
  // (webui-visual-system: 顶栏指标完整显示).
  const bar820 = await page.evaluate(() => {{
    const bar = document
      .querySelector('ak-app')
      ?.shadowRoot?.querySelector('ak-overview-bar')
      ?.shadowRoot?.querySelector('.bar');
    const item = (cls) => {{
      const el = bar?.querySelector('.item.' + cls);
      const v = el?.querySelector('.v');
      return el && v
        ? {{
            top: el.getBoundingClientRect().top,
            scroll: el.scrollWidth,
            client: el.clientWidth,
            text: v.textContent.trim(),
            overflow: getComputedStyle(v).textOverflow,
            right: v.getBoundingClientRect().right,
          }}
        : null;
    }};
    const refresh = bar?.querySelector('.refresh')?.getBoundingClientRect();
    return {{
      width: window.innerWidth,
      barRight: bar?.getBoundingClientRect().right ?? null,
      uptime: item('uptime'),
      monitor: item('monitor'),
      cpu: item('cpu'),
      mem: item('mem'),
      refreshRight: refresh?.right ?? null,
    }};
  }});
  if (!bar820.uptime || !bar820.monitor || !bar820.cpu || !bar820.mem) {{
    throw new Error('overview bar metric hooks missing at 820: ' + JSON.stringify(bar820));
  }}
  if (bar820.cpu.top <= bar820.uptime.top + 1) {{
    throw new Error('the 820px overview bar must fold into two rows: ' + JSON.stringify(bar820));
  }}
  for (const key of ['uptime', 'monitor', 'cpu', 'mem']) {{
    const m = bar820[key];
    if (!m.text) throw new Error('bar metric ' + key + ' is blank at 820');
    if (m.overflow === 'ellipsis' || m.scroll > m.client + 1) {{
      throw new Error('bar metric ' + key + ' is truncated at 820: ' + JSON.stringify(m));
    }}
    if (bar820.barRight !== null && m.right > bar820.barRight + 1) {{
      throw new Error('bar metric ' + key + ' escapes the bar at 820: ' + JSON.stringify(m));
    }}
  }}
  if (
    bar820.refreshRight === null ||
    bar820.refreshRight > bar820.width + 1
  ) {{
    throw new Error('the refresh control leaves the viewport at 820: ' + JSON.stringify(bar820));
  }}
  ok('820px: overview bar folds to two rows, all metric values whole, refresh visible');
  await page.setViewportSize({{ width: 1440, height: 900 }});
  // Let the resize settle before opening a floating menu: its resize handler
  // closes an overlay that is open when a late resize event lands.
  await new Promise((r) => setTimeout(r, 250));

  // -- custom actions end to end (refine-webui-visual-actions 6.1) ----------
  // The daemon sorts declared actions by name and the projection carries the
  // command template + timeout (control-plane spec). Everything below runs
  // through the real UI and the real /api endpoint, then opens the detail
  // page for the success path (webui-ui: 自定义动作入口与结果反馈).
  const actionProj = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    if (!res.ok) throw new Error('/api/overview answered ' + res.status);
    return res.json();
  }});
  const webEntry = actionProj.programs.find((p) => p.name === 'web' && p.app === 'alpha');
  if (!webEntry) throw new Error('alpha web is missing from /api/overview');
  const declared = webEntry.actions ?? [];
  if (JSON.stringify(declared.map((a) => a.name)) !== JSON.stringify(['e2e_fail', 'e2e_ok'])) {{
    throw new Error('projection must carry the actions sorted by name: ' + JSON.stringify(declared));
  }}
  if (!declared[0].command.includes('exit 3') || declared[0].timeout !== 10) {{
    throw new Error('projection must carry the original command + timeout: ' + JSON.stringify(declared[0]));
  }}
  ok('projection: declared actions sorted by name with command and timeout');

  let actionPosts = 0;
  const countAction = (r) => {{
    if (r.method() === 'POST' && r.url().includes('/actions/')) actionPosts++;
  }};
  page.on('request', countAction);

  const openRowMenu = (appId, program) =>
    page.evaluate(
      ([a, p]) => {{
        const app = document.querySelector('ak-app');
        const dash = app?.shadowRoot?.querySelector('ak-dashboard');
        for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
          for (const tr of table.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? []) {{
            if (
              tr.getAttribute('data-program') !== p ||
              tr.getAttribute('data-app') !== a
            ) {{
              continue;
            }}
            const trigger = tr.querySelector('td.ops .op-trigger');
            if (!trigger) {{
              throw new Error(
                'row ' + a + '/' + p + ' has no row-tail trigger (state ' +
                  tr.getAttribute('data-status') + ')',
              );
            }}
            trigger.click();
            return;
          }}
        }}
        throw new Error('no row for ' + a + '/' + p);
      }},
      [appId, program],
    );
  const waitMenu = (selector) =>
    page.waitForFunction(
      (sel) => {{
        const app = document.querySelector('ak-app');
        const dash = app?.shadowRoot?.querySelector('ak-dashboard');
        for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
          const menu = table.shadowRoot?.querySelector('ak-action-menu');
          if (menu?.overlayRoot?.querySelector(sel)) return true;
        }}
        const view = app?.shadowRoot?.querySelector('ak-program-detail');
        return !!view?.shadowRoot?.querySelector('ak-action-menu')?.overlayRoot?.querySelector(sel);
      }},
      selector,
      {{ timeout: 10_000 }},
    );

  await openRowMenu('alpha', 'web');
  await menuOpenWait();
  const customMenu = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      const menu = table.shadowRoot?.querySelector('ak-action-menu');
      if (!menu?.overlayRoot?.querySelector('.overlay[role="menu"]')) continue;
      return {{
        items: [...menu.overlayRoot.querySelectorAll('.menu-item[data-kind]')].map((b) => ({{
          kind: b.dataset.kind,
          action: b.dataset.action ?? null,
        }})),
        sep: !!menu.overlayRoot.querySelector('.menu-sep'),
      }};
    }}
    return null;
  }});
  if (!customMenu) throw new Error('the alpha web menu did not open');
  // Built-ins follow the program's current state (running/starting → stop +
  // restart, stopping → none, else start); the two declared actions always
  // come last, in projection order, after a separator when any built-in exists.
  const builtin =
    webEntry.state === 'running' || webEntry.state === 'starting'
      ? ['stop', 'restart']
      : webEntry.state === 'stopping'
        ? []
        : ['start'];
  const expectedItems = [
    ...builtin.map((kind) => ({{ kind, action: null }})),
    {{ kind: 'action', action: 'e2e_fail' }},
    {{ kind: 'action', action: 'e2e_ok' }},
  ];
  if (JSON.stringify(customMenu.items) !== JSON.stringify(expectedItems)) {{
    throw new Error('built-ins first, then the sorted custom actions: ' + JSON.stringify(customMenu.items));
  }}
  if ((builtin.length > 0) !== customMenu.sep) {{
    throw new Error('a separator must divide built-ins from custom actions');
  }}

  // Select the failing action → inline confirm names it, shows the command,
  // and nothing is sent before the confirm click.
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      table.shadowRoot
        ?.querySelector('ak-action-menu')
        ?.overlayRoot?.querySelector('.menu-item[data-kind="action"][data-action="e2e_fail"]')
        ?.click();
    }}
  }});
  await waitMenu('.confirm-action[data-kind="action"]');
  const confirmStep = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      const menu = table.shadowRoot?.querySelector('ak-action-menu');
      const confirm = menu?.overlayRoot?.querySelector('.confirm-action[data-kind="action"]');
      if (!confirm) continue;
      return {{
        text: menu.overlayRoot.querySelector('.confirm-text')?.textContent?.trim() ?? '',
        command: menu.overlayRoot.querySelector('.confirm-command')?.textContent?.trim() ?? '',
      }};
    }}
    return null;
  }});
  if (!confirmStep) throw new Error('selecting a custom action must morph into the confirm step');
  if (!confirmStep.text.includes('web.e2e_fail')) {{
    throw new Error('the confirm step must name the program.action: ' + confirmStep.text);
  }}
  if (!confirmStep.command.includes('exit 3') || !confirmStep.command.includes('action-e2e-out.txt')) {{
    throw new Error('the confirm step must show the exact command: ' + confirmStep.command);
  }}
  if (actionPosts !== 0) throw new Error('the action ran before confirmation: ' + actionPosts);
  ok('custom action: inline confirm names web.e2e_fail and shows the command (nothing sent yet)');

  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app?.shadowRoot?.querySelector('ak-dashboard');
    for (const table of dash?.shadowRoot?.querySelectorAll('ak-program-table') ?? []) {{
      table.shadowRoot
        ?.querySelector('ak-action-menu')
        ?.overlayRoot?.querySelector('.confirm-action[data-kind="action"]')
        ?.click();
    }}
  }});
  await page.waitForFunction(
    () => {{
      const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
      return !!panel?.shadowRoot?.querySelector('.card[data-status="failed"]');
    }},
    null,
    {{ timeout: 20_000 }},
  );
  const failedCard = await page.evaluate(() => {{
    const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
    const card = panel?.shadowRoot?.querySelector('.card[data-status="failed"]');
    return {{
      name: card?.querySelector('.name')?.textContent?.trim() ?? '',
      status: card?.querySelector('.status')?.textContent?.trim() ?? '',
      output: card?.querySelector('.output')?.textContent ?? '',
      meta: card?.querySelector('.meta')?.textContent?.trim() ?? '',
    }};
  }});
  if (failedCard.name !== 'web.e2e_fail') {{
    throw new Error('the result card must name web.e2e_fail, got ' + failedCard.name);
  }}
  if (!failedCard.status.includes('失败') || !failedCard.status.includes('3')) {{
    throw new Error('the failed card must carry the failure and exit code 3: ' + failedCard.status);
  }}
  if (!failedCard.output.includes('custom-fail')) {{
    throw new Error('the failed card must show the captured output: ' + failedCard.output);
  }}
  if (!failedCard.meta.includes('耗时')) {{
    throw new Error('the failed card must show the elapsed time: ' + failedCard.meta);
  }}
  const fsx = await import('node:fs');
  const written = fsx.existsSync(ACTION_OUT) ? fsx.readFileSync(ACTION_OUT, 'utf8') : '';
  if (!written.includes('custom-fail')) {{
    throw new Error('the failing action must really run (no file written at ' + ACTION_OUT + ')');
  }}
  if (actionPosts !== 1) throw new Error('the action must run exactly once, saw ' + actionPosts);
  ok('menu custom action: failed card shows 退出码 3, output tail renders, file was written');

  // Detail page: the resident custom-action section, then the success path
  // through the same confirmation overlay. The failed card must survive the
  // route change (results panel is shell-level).
  await menuGoneWait();
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/app/alpha/program/web');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot?.querySelector('.actions .action-run');
  }});
  const detailActions = await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    const rows = [...(view?.shadowRoot?.querySelectorAll('.actions .action-run') ?? [])];
    const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
    return {{
      declared: rows.map((b) => {{
        const name = b.querySelector('.action-name')?.textContent?.trim() ?? '';
        return {{
          name,
          command: b.querySelector('.action-command')?.textContent?.trim() ?? '',
          timeout: b.querySelector('.action-timeout')?.textContent?.trim() ?? '',
          disabled: b.disabled,
        }};
      }}),
      kept: !!panel?.shadowRoot?.querySelector('.card[data-status="failed"]'),
      // webui-ui: the program detail shows the program description (here the
      // owning app's desc, since `web` declares no program-level one).
      desc: view?.shadowRoot?.querySelector('.desc')?.textContent?.trim() ?? '',
      // webui-ui: the log viewer still takes the remaining height even with
      // the action section above it.
      viewer: view?.shadowRoot?.querySelector('ak-log-viewer')?.getBoundingClientRect() ?? null,
      host: view?.shadowRoot?.host?.getBoundingClientRect() ?? null,
    }};
  }});
  if (!detailActions.desc.includes(ALPHA_DESC_FIRST)) {{
    throw new Error('program detail should show the program description, got ' + JSON.stringify(detailActions.desc));
  }}
  if (JSON.stringify(detailActions.declared.map((a) => a.name)) !== JSON.stringify(['e2e_fail', 'e2e_ok'])) {{
    throw new Error('detail must list both actions in order: ' + JSON.stringify(detailActions.declared));
  }}
  for (const a of detailActions.declared) {{
    if (!a.command) throw new Error('detail action ' + a.name + ' shows no command');
    if (!a.timeout.includes('10s')) throw new Error('detail action ' + a.name + ' shows no timeout');
  }}
  if (!detailActions.kept) throw new Error('the result card must survive the route change');
  if (!detailActions.viewer || !detailActions.host) {{
    throw new Error('detail log-viewer geometry hooks missing');
  }}
  if (detailActions.viewer.height < 260) {{
    throw new Error('the detail log viewer shrank behind the action section: ' + detailActions.viewer.height);
  }}
  if (detailActions.host.bottom - detailActions.viewer.bottom > 32) {{
    throw new Error(
      'the log viewer must still reach the bottom with the action section above it: ' +
        JSON.stringify({{ hostBottom: detailActions.host.bottom, viewerBottom: detailActions.viewer.bottom }}),
    );
  }}
  ok('detail: custom-action section lists name/command/timeout; prior result survives routing; logs still fill the rest');

  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot
      ?.querySelector('.actions .action-run[data-action="e2e_ok"]')
      ?.click();
  }});
  await waitMenu('.confirm-action[data-kind="action"]');
  if (actionPosts !== 1) throw new Error('the detail button must not send before confirmation');
  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.confirm-action[data-kind="action"]')
      ?.click();
  }});
  await page.waitForFunction(
    () => {{
      const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
      return !!panel?.shadowRoot?.querySelector('.card[data-status="ok"]');
    }},
    null,
    {{ timeout: 20_000 }},
  );
  const okCard = await page.evaluate(() => {{
    const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
    const card = panel?.shadowRoot?.querySelector('.card[data-status="ok"]');
    return {{
      name: card?.querySelector('.name')?.textContent?.trim() ?? '',
      status: card?.querySelector('.status')?.textContent?.trim() ?? '',
      output: card?.querySelector('.output')?.textContent ?? '',
    }};
  }});
  if (okCard.name !== 'web.e2e_ok' || okCard.status !== '成功') {{
    throw new Error('the success card must read web.e2e_ok 成功: ' + JSON.stringify(okCard));
  }}
  if (!okCard.output.includes('custom-ok')) {{
    throw new Error('the success card must show its output: ' + okCard.output);
  }}
  if (actionPosts !== 2) throw new Error('the detail action must run exactly once, saw ' + actionPosts);
  ok('detail custom action: success card reads 成功 with its output');

  // Closing dismisses the cards; the panel is shell-level, so clearing it
  // keeps the later steps' geometry untouched.
  await page.evaluate(() => {{
    const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
    for (const b of panel?.shadowRoot?.querySelectorAll('.card .close') ?? []) b.click();
  }});
  await page.waitForFunction(() => {{
    const panel = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-action-results');
    return (panel?.shadowRoot?.querySelectorAll('.card')?.length ?? 0) === 0;
  }});
  page.removeListener('request', countAction);

  // Edit alpha's config on disk → badge with count 1.
  const fs = await import('node:fs');
  fs.writeFileSync(ALPHA_CFG, [
    '[app]',
    'restart = "always"',
    '',
    '[program.web]',
    'command = "sleep 100000"',
    'startsecs = 0.2',
    '',
    '[program.worker]',
    'command = "sleep 400000"',
    'startsecs = 0.2',
    '',
  ].join('\n'));

  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    const badge = bar?.shadowRoot?.querySelector('.pending .badge');
    return badge && badge.textContent.includes('待应用变更');
  }});
  ok('pending badge appears after the disk edit');

  // The pending badge is page-level: it lives in the overview bar, above the
  // routed content and on the same left edge as the bar.
  const pendingGeom = await page.evaluate(() => {{
    const b = (el) => {{
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {{ left: r.left, right: r.right, top: r.top, bottom: r.bottom }};
    }};
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    const pending = bar?.shadowRoot?.querySelector('.pending');
    return {{
      inBar: !!pending,
      pending: b(pending),
      bar: b(bar?.shadowRoot?.querySelector('.bar')),
      outlet: b(app?.shadowRoot?.querySelector('.outlet')),
    }};
  }});
  if (!pendingGeom.inBar || !pendingGeom.pending || !pendingGeom.outlet || !pendingGeom.bar) {{
    throw new Error('pending badge must live in the page-level overview bar: ' + JSON.stringify(pendingGeom));
  }}
  if (pendingGeom.pending.bottom > pendingGeom.outlet.top + 1) {{
    throw new Error('pending badge must sit above the routed content: ' + JSON.stringify(pendingGeom));
  }}
  near(pendingGeom.pending.left, pendingGeom.bar.left, 'pending badge left edge');
  ok('pending badge sits in the page-level bar, above the routed content');

  // Navigate to the alpha app view; the changed row carries the mark.
  await page.goto(URL + '#/app/alpha').catch(() => {{}});
  // SPA uses history routing; drive the tree link instead. The goto above
  // leaves the previous program-detail path, so the document reloads and the
  // sidebar tree is empty until the projection arrives: wait for the app link
  // before clicking it, otherwise the click silently no-ops and the apply
  // strip this step asserts on never renders.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    return !!tree?.shadowRoot?.querySelector('a.app-link[href="/app/alpha"]');
  }});
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    const link = tree?.shadowRoot?.querySelector('a.app-link[href="/app/alpha"]');
    if (!link) throw new Error('the sidebar has no alpha app link to click');
    link.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('.apply-strip button');
  }});
  ok('alpha view shows the apply strip');

  // App overview: the shared table, real badges, the rate switch in the
  // table title bar, the row-level pending mark and the same content column.
  const overview = await page.evaluate(() => {{
    const b = (el) => {{
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {{ left: r.left, right: r.right, width: r.width }};
    }};
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    const card = view?.shadowRoot?.querySelector('ak-app-card');
    const table = view?.shadowRoot?.querySelector('ak-program-table');
    const rows = [...(table?.shadowRoot?.querySelectorAll('tbody tr[data-program]') ?? [])];
    return {{
      bar: b(app?.shadowRoot?.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.bar')),
      title: b(view?.shadowRoot?.querySelector('.page-title')),
      panel: b(card?.shadowRoot?.querySelector('.card')),
      view: b(view),
      contentRight: view ? view.getBoundingClientRect().left + view.clientWidth : null,
      // The rate switch rides the card head, not a table title bar
      // (webui-ui: 速率窗口跟随表格).
      rateInCardHead: !!card?.shadowRoot?.querySelector('.card-head slot[name="tools"]') &&
        !!view?.shadowRoot?.querySelector('ak-rate-window[slot="tools"]'),
      tableHasTitleBar: !!table?.shadowRoot?.querySelector('.table-head'),
      rows: rows.map((tr) => ({{
        program: tr.getAttribute('data-program'),
        word: tr.querySelector('td.status ak-status-badge')?.shadowRoot?.querySelector('.label')?.textContent?.trim() ?? '',
        changed: tr.querySelector('.changed-mark')?.textContent?.trim() ?? '',
      }})),
    }};
  }});
  if (!overview.bar || !overview.title || !overview.panel || overview.contentRight === null) {{
    throw new Error('app overview geometry hooks missing: ' + JSON.stringify(overview));
  }}
  near(overview.bar.left, overview.title.left, 'app overview bar/title left edge');
  near(overview.bar.left, overview.panel.left, 'app overview bar/table left edge');
  near(overview.bar.left, overview.view.left, 'app overview bar/view left edge');
  near(overview.bar.right, overview.contentRight, 'app overview bar/content right edge');
  near(overview.panel.right, overview.contentRight, 'app overview table/content right edge');
  if (!overview.rateInCardHead || overview.tableHasTitleBar) {{
    throw new Error('the log-rate window switch must live in the card head, not the table title bar');
  }}
  if (overview.rows.length === 0) throw new Error('app overview table rendered no rows');
  let marked = 0;
  for (const r of overview.rows) {{
    if (!r.word) throw new Error('app overview has a blank status cell: ' + r.program);
    if (r.changed) {{
      if (r.changed !== '待应用') {{
        throw new Error('row-level pending mark should read 待应用, got ' + r.changed);
      }}
      marked++;
    }}
  }}
  if (marked === 0) throw new Error('the pending program must carry a row-level 待应用 mark');
  ok('app overview: shared table, real badges, rate switch, pending marks, one column');

  // App-scope apply: the console's own confirmation layer (design D5) — no
  // browser dialog. Nothing is sent before the confirm button, and the
  // request names the app scope and the --restart state.
  let applyRequests = 0;
  const countApply = (r) => {{
    if (r.method() === 'POST' && r.url().endsWith('/api/apply')) applyRequests++;
  }};
  page.on('request', countApply);
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    view?.shadowRoot?.querySelector('.apply-strip button')?.click();
  }});
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action');
  }});
  const applyConfirm = await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    const layer = view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot;
    return {{
      present: !!layer?.querySelector('.confirm-action'),
      text: layer?.querySelector('.confirm-text')?.textContent?.trim() ?? '',
      all: layer?.textContent ?? '',
      focused: layer?.activeElement === layer?.querySelector('.confirm-action'),
    }};
  }});
  if (!applyConfirm.present) throw new Error('the apply confirm layer must be present');
  if (!applyConfirm.text.includes('app「alpha」')) {{
    throw new Error('the apply layer must name the app scope: ' + applyConfirm.text);
  }}
  if (!applyConfirm.all.includes('范围：仅此应用')) {{
    throw new Error('the apply layer must state its scope: ' + applyConfirm.all);
  }}
  if (!applyConfirm.all.includes('--restart')) {{
    throw new Error('the apply layer must state the --restart state: ' + applyConfirm.all);
  }}
  if (!applyConfirm.focused) throw new Error('focus must enter the apply confirm button');
  if (applyRequests !== 0) {{
    throw new Error('apply must not post before confirmation, saw ' + applyRequests);
  }}
  ok('apply confirm names the app scope and --restart state (nothing sent yet)');

  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action')?.click();
  }});

  // Result text renders with the per-program action.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    const fb = view?.shadowRoot?.querySelector('.apply-strip .feedback');
    return fb && fb.textContent.includes('update-and-restart');
  }});
  if (applyRequests !== 1) {{
    throw new Error('the confirmed apply must run exactly once, saw ' + applyRequests);
  }}
  page.removeListener('request', countApply);
  ok('apply result lists the rebuilt program');

  // Badge cleared after the (alpha-scoped) apply.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    return bar && !bar.shadowRoot.querySelector('.pending');
  }});
  ok('badge clears after the scoped apply');

  // -- guard-remove-until-stopped: F1–F3 in the console -----------------
  // beta carries one running program (`job`), which is exactly the state the
  // remove guard must refuse. The scenarios run against it so alpha (used by
  // the apply assertions above) stays untouched.
  const openApp = async (name) => {{
    await page.evaluate((app) => {{
      history.pushState({{}}, '', '/app/' + app);
      window.dispatchEvent(new PopStateEvent('popstate'));
    }}, name);
    await page.waitForFunction(() => {{
      const app = document.querySelector('ak-app');
      const view = app?.shadowRoot?.querySelector('ak-app-overview');
      return !!view?.shadowRoot?.querySelector('button[data-kind="remove"]');
    }});
  }};

  await openApp('beta');
  ok('beta overview shows the remove button');

  // F1: cancelling the confirm must not touch the daemon — the console's own
  // layer replaces the browser dialog (design D5).
  let removeRequests = 0;
  page.on('request', (r) => {{
    if (r.url().includes('/api/apps/beta/remove')) removeRequests++;
  }});
  const openBetaRemove = () =>
    page.evaluate(() => {{
      const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
      view?.shadowRoot?.querySelector('button[data-kind="remove"]')?.click();
    }});
  await openBetaRemove();
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action');
  }});
  const removal = await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    const layer = view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot;
    return {{
      present: !!layer?.querySelector('.confirm-action'),
      text: layer?.textContent ?? '',
      focused: layer?.activeElement === layer?.querySelector('.confirm-action'),
    }};
  }});
  if (!removal.present) throw new Error('the removal confirm layer must be present');
  if (!removal.text.includes('移除 app「beta」')) {{
    throw new Error('the removal layer must name the app: ' + removal.text);
  }}
  if (
    !removal.text.includes('app_dir') ||
    !removal.text.includes('外部部署配置') ||
    !removal.text.includes('不会自动停止')
  ) {{
    throw new Error('the removal layer must state the deletion boundary: ' + removal.text);
  }}
  if (!removal.focused) throw new Error('focus must enter the remove confirm button');
  if (removeRequests !== 0) {{
    throw new Error('the remove layer must not POST before confirmation, saw ' + removeRequests);
  }}
  // Cancel button: zero requests, page and app intact.
  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    view?.shadowRoot
      ?.querySelector('ak-confirm')
      ?.shadowRoot?.querySelector('.confirm-cancel')
      ?.click();
  }});
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.overlay');
  }});
  await new Promise((r) => setTimeout(r, 200));
  if (removeRequests !== 0) {{
    throw new Error('a cancelled remove must not POST, saw ' + removeRequests);
  }}
  const stillHere = await page.evaluate(() => {{
    const el = document.querySelector('ak-app');
    return !!el?.shadowRoot?.querySelector('ak-app-overview');
  }});
  if (!stillHere) throw new Error('a cancelled remove must stay on the app view');
  ok('F1 cancel issues no request and stays on the page');

  // Esc path: reopen the layer, press Escape, focus returns to the trigger.
  await openBetaRemove();
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.overlay');
  }});
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.overlay');
  }});
  const escFocus = await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('button[data-kind="remove"]')?.matches(':focus');
  }});
  if (!escFocus) throw new Error('Esc must return focus to the remove trigger');
  if (removeRequests !== 0) {{
    throw new Error('an Escape-closed remove must not POST, saw ' + removeRequests);
  }}
  ok('F1 Escape closes the removal layer with no request and focus back on the trigger');

  // F2: the running program blocks removal — the daemon's 409 is shown
  // inline, the page and the navigation entry survive.
  await openBetaRemove();
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action');
  }});
  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action')?.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    const strip = view?.shadowRoot?.querySelector('.remove-strip');
    return strip && strip.dataset.error === 'true';
  }});
  const conflictText = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-app-overview');
    return view?.shadowRoot?.querySelector('.remove-strip')?.textContent ?? '';
  }});
  if (!/stop|停止/i.test(conflictText)) {{
    throw new Error('the 409 must name the stop-first remedy, got: ' + conflictText);
  }}
  const betaStillListed = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    return [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])].some((a) =>
      a.getAttribute('href')?.includes('/app/beta'),
    );
  }});
  if (!betaStillListed) throw new Error('a 409 must not drop the app from the sidebar');
  ok('F2 a live app is refused with the stop-first remedy and stays listed');

  // Stop the blocking program from the UI, then remove succeeds in one step.
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/app/beta/program/job');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot?.querySelector('button.op-trigger');
  }});

  // Detail page: one column — title row (with a real badge) → seven-cell
  // metrics panel (four facts + three 5-minute trends) → mono command block →
  // log viewer taking the remaining height (webui-overview-redesign 4.2).
  const detail = await page.evaluate(() => {{
    const b = (el) => (el ? el.getBoundingClientRect() : null);
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    const root = view?.shadowRoot;
    const header = root?.querySelector('header');
    const metrics = root?.querySelector('.metrics');
    const command = root?.querySelector('.command');
    const viewer = root?.querySelector('ak-log-viewer');
    const cells = [...(metrics?.querySelectorAll(':scope > li') ?? [])];
    const badge = header?.querySelector('ak-status-badge');
    return {{
      order: [header, metrics, command, viewer].map((el) => (el ? b(el).top : null)),
      metricCount: cells.length,
      pidLabel: cells[0]?.querySelector('.k')?.textContent?.trim() ?? '',
      mono: command ? getComputedStyle(command.querySelector('code')).fontFamily : '',
      word: badge?.shadowRoot?.querySelector('.label')?.textContent?.trim() ?? '',
      viewerHeight: b(viewer)?.height ?? 0,
      hostBottom: b(root?.host)?.bottom ?? null,
      viewerBottom: b(viewer)?.bottom ?? null,
    }};
  }});
  if (detail.order.some((t) => t === null)) {{
    throw new Error('detail layout block missing: ' + JSON.stringify(detail));
  }}
  for (let i = 1; i < detail.order.length; i++) {{
    if (!(detail.order[i] > detail.order[i - 1])) {{
      throw new Error(
        'detail must stack title → metrics → command → logs: ' + JSON.stringify(detail.order),
      );
    }}
  }}
  if (detail.metricCount !== 7 || detail.pidLabel !== 'PID') {{
    throw new Error(
      'detail metrics panel should be 7 cells starting with PID: ' + JSON.stringify(detail),
    );
  }}
  if (!/mono|monospace/i.test(detail.mono)) {{
    throw new Error('the command block must use a monospace font, got ' + detail.mono);
  }}
  if (!detail.word) throw new Error('the detail header must render a status word');
  if (detail.viewerHeight < 260) {{
    throw new Error('the log viewer must take the remaining height, got ' + detail.viewerHeight);
  }}
  if (detail.hostBottom !== null && detail.viewerBottom !== null && detail.hostBottom - detail.viewerBottom > 32) {{
    throw new Error('the log viewer must reach the bottom of the detail column');
  }}
  ok('detail: title → 7 metrics (facts + trends) → mono command → log viewer fills the rest');

  // Stop through the shared menu: ⋯ → stop → inline confirm → submit
  // (webui-ui: 单程序控制 — no resident button group, no browser dialog).
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot?.querySelector('button.op-trigger')?.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.menu-item[data-kind="stop"]');
  }});
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.menu-item[data-kind="stop"]')?.click();
  }});
  // The inline confirm step appears before anything is sent.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.confirm-action[data-kind="stop"]');
  }});
  await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    view?.shadowRoot
      ?.querySelector('ak-action-menu')
      ?.overlayRoot?.querySelector('.confirm-action[data-kind="stop"]')?.click();
  }});
  // The WS delta flips the badge through the stop flow to 已停止.
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const view = app?.shadowRoot?.querySelector('ak-program-detail');
    const badge = view?.shadowRoot?.querySelector('header ak-status-badge');
    return badge?.shadowRoot?.querySelector('.label')?.textContent?.trim() === '已停止';
  }});
  ok('beta job stopped from the console menu (trigger → stop → inline confirm)');

  // F3: now the remove goes through, the app leaves the sidebar and the SPA
  // navigates to a still-resolving view. F2 already sent one (refused)
  // request, so this confirmed attempt is exactly one more.
  await openApp('beta');
  await openBetaRemove();
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    return !!view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action');
  }});
  const removeBefore = removeRequests;
  await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    view?.shadowRoot?.querySelector('ak-confirm')?.shadowRoot?.querySelector('.confirm-action')?.click();
  }});
  await page.waitForFunction(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    const links = [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])];
    return links.length > 0 && !links.some((a) => a.getAttribute('href')?.includes('/app/beta'));
  }});
  if (removeRequests !== removeBefore + 1) {{
    throw new Error(
      'the confirmed remove must run exactly once, saw ' +
        (removeRequests - removeBefore) + ' requests',
    );
  }}
  const alphaKept = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const tree = app?.shadowRoot?.querySelector('ak-console-tree');
    return [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])].some((a) =>
      a.getAttribute('href')?.includes('/app/alpha'),
    );
  }});
  if (!alphaKept) throw new Error('removing beta must not affect alpha');
  // The success notice rides in the overview bar (`setFlash`), not the shell.
  const flash = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const bar = app?.shadowRoot?.querySelector('ak-overview-bar');
    return bar?.shadowRoot?.textContent ?? '';
  }});
  if (!/无需|apply|移除/.test(flash)) {{
    throw new Error('the success notice should confirm the removal: ' + flash.slice(0, 200));
  }}
  ok('F3 remove succeeds immediately, beta leaves the sidebar, alpha stays');

  // 5.5: the overview is the health summary bar plus one card per app and one
  // for the standalone programs; every card shares one column grid.
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const dash = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard');
    const cards = [...(dash?.shadowRoot?.querySelectorAll('ak-app-card') ?? [])];
    return !!dash?.shadowRoot?.querySelector('ak-health-summary') &&
      cards.length > 0 &&
      cards.every((c) =>
        (c.querySelector('ak-program-table')?.shadowRoot?.querySelectorAll('tbody tr[data-program]')
          ?.length ?? 0) > 0,
      );
  }});
  const readCardGrid = () =>
    page.evaluate(() => {{
      const dash = document.querySelector('ak-app').shadowRoot.querySelector('ak-dashboard');
      const cards = [...dash.shadowRoot.querySelectorAll('ak-app-card')];
      const cs = getComputedStyle(document.documentElement);
      // Resolve the token the component actually reads, not a hard-coded rem.
      const raw = cs.getPropertyValue('--ak-col-status').trim();
      const rootFont = parseFloat(cs.fontSize);
      const num = parseFloat(raw);
      const read = (c) => {{
        const root = c.querySelector('ak-program-table').shadowRoot;
        const scroller = root.querySelector('.table-scroll');
        const cols = [...root.querySelectorAll('thead th')];
        const card = c.shadowRoot.querySelector('.card');
        return {{
          app: card.getAttribute('data-app'),
          heading: c.shadowRoot.querySelector('.card-title').textContent.trim(),
          count: c.shadowRoot.querySelector('.count').textContent.trim(),
          dist: [...c.shadowRoot.querySelectorAll('.dist-item')].map((i) =>
            i.getAttribute('data-state'),
          ),
          lefts: cols.map((th) => Math.round(th.getBoundingClientRect().left)),
          widths: cols.map((th) => Math.round(th.getBoundingClientRect().width)),
          rowLefts: [
            ...(root.querySelector('tbody tr[data-program]')?.querySelectorAll('td') ?? []),
          ].map((td) => Math.round(td.getBoundingClientRect().left)),
          labels: cols.map((th) => (th.textContent ?? '').trim()),
          cols: cols.map((th) => th.getAttribute('data-col')),
          colCount: root.querySelectorAll('colgroup col').length,
          statusWidth: root
            .querySelector('thead th[data-col="status"]')
            .getBoundingClientRect().width,
          tableLayout: getComputedStyle(root.querySelector('table')).tableLayout,
          cardRates: root.querySelectorAll('ak-rate-window').length,
          scrolls: scroller.scrollWidth > scroller.clientWidth + 1,
          cardRight: Math.round(card.getBoundingClientRect().right),
          lastColRight: Math.round(cols[cols.length - 1].getBoundingClientRect().right),
          opsRight: (() => {{
            const trigger = root.querySelector('tbody tr[data-program] td.ops .op-trigger');
            return trigger ? Math.round(trigger.getBoundingClientRect().right) : null;
          }})(),
        }};
      }};
      return {{
        cards: cards.map(read),
        pageRates: dash.shadowRoot.querySelectorAll('ak-rate-window').length,
        cardRates: dash.shadowRoot.querySelectorAll('ak-app-card ak-rate-window').length,
        capRaw: raw,
        cap: raw.endsWith('rem') ? num * rootFont : num,
        designCap: 9 * rootFont,
      }};
    }});
  const grid = await readCardGrid();
  if (grid.cards.length < 1) throw new Error('the overview rendered no app card');
  // Exactly one rate switch, and it is page-level
  // (webui-ui: 单一速率窗口控件 / 卡片自身不带速率控件).
  if (grid.pageRates !== 1 || grid.cardRates !== 0) {{
    throw new Error(
      'the overview must carry one page-level rate control and no card-level one: ' +
        JSON.stringify({{ pageRates: grid.pageRates, cardRates: grid.cardRates }}),
    );
  }}
  if (!(grid.cap > 0)) {{
    throw new Error('could not resolve --ak-col-status: ' + JSON.stringify(grid.capRaw));
  }}
  // Positive constraint: the token itself must stay within the 9rem design
  // cap, so widening it is a failure rather than a self-consistent new normal.
  if (grid.cap > grid.designCap + 1) {{
    throw new Error(
      '--ak-col-status (' + grid.capRaw + ' = ' + grid.cap.toFixed(1) +
        'px) must not exceed the 9rem design cap (' + grid.designCap.toFixed(1) + 'px)',
    );
  }}
  const base = grid.cards[0];
  for (const c of grid.cards) {{
    if (c.tableLayout !== 'fixed') {{
      throw new Error('card ' + c.heading + ' must use table-layout: fixed, got ' + c.tableLayout);
    }}
    if (c.colCount !== 9) {{
      throw new Error('the shared column grid must define 9 columns, got ' + c.colCount);
    }}
    if (c.labels.includes('应用')) {{
      throw new Error('a card must not render an 应用 column: ' + JSON.stringify(c.labels));
    }}
    if (JSON.stringify(c.cols) !== JSON.stringify(base.cols)) {{
      throw new Error(
        'every card must render the same columns in the same order: ' +
          JSON.stringify(c.cols) + ' vs ' + JSON.stringify(base.cols),
      );
    }}
    if (c.lefts.length !== base.lefts.length || c.rowLefts.length !== base.rowLefts.length) {{
      throw new Error('cards render a different column count: ' + c.heading);
    }}
    // Row cells and headers line up inside the card, and every card resolves
    // the same boundaries (the shared <colgroup>). 1px for sub-pixel rounding.
    for (let i = 0; i < c.lefts.length; i++) {{
      if (Math.abs(c.rowLefts[i] - c.lefts[i]) > 1) {{
        throw new Error(
          'card ' + c.heading + ' column ' + i + ' row/header misalign: ' +
            c.rowLefts[i] + ' vs ' + c.lefts[i],
        );
      }}
      if (Math.abs(c.lefts[i] - base.lefts[i]) > 1 || Math.abs(c.widths[i] - base.widths[i]) > 1) {{
        throw new Error(
          'column ' + i + ' boundaries differ across cards (' + c.heading + '): ' +
            c.lefts[i] + '/' + c.widths[i] + ' vs ' + base.lefts[i] + '/' + base.widths[i],
        );
      }}
    }}
    if (c.statusWidth > grid.cap + 1) {{
      throw new Error(
        'the status column must stay within --ak-col-status (' + grid.cap.toFixed(1) +
          'px), got ' + c.statusWidth.toFixed(1) + 'px',
      );
    }}
    if (c.cardRates !== 0) {{
      throw new Error('a card body must not carry its own rate control');
    }}
    if (c.scrolls) {{
      throw new Error('card ' + c.heading + ' scrolls horizontally at 1440');
    }}
    // The head carries identity, count and the status distribution.
    if (!c.heading || !/\d+ 个程序/.test(c.count)) {{
      throw new Error('card head must show the program count: ' + JSON.stringify(c));
    }}
    if (c.dist.length === 0) {{
      throw new Error('card head must show the status distribution: ' + c.heading);
    }}
    if (c.app !== 'standalone' && c.app !== c.heading) {{
      throw new Error(
        'an app card must not forge its identity: ' + JSON.stringify({{ app: c.app, heading: c.heading }}),
      );
    }}
  }}
  // Card order: worst state first, then app name, standalone card last.
  const expectedCards = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    const doc = await res.json();
    const rank = (s) => (s === 'fatal' ? 0 : s === 'backoff' ? 1 : 2);
    const apps = new Map();
    let standalone = false;
    for (const p of doc.programs ?? []) {{
      if (p.standalone || !p.app) {{
        standalone = true;
        continue;
      }}
      const seen = apps.get(p.app);
      const r = rank(p.state);
      apps.set(p.app, seen === undefined ? r : Math.min(seen, r));
    }}
    const order = [...apps]
      .sort((a, b) => a[1] - b[1] || a[0].localeCompare(b[0]))
      .map(([a]) => a);
    if (standalone) order.push('散装程序');
    return order;
  }});
  const cardOrder = grid.cards.map((c) => c.heading);
  if (JSON.stringify(cardOrder) !== JSON.stringify(expectedCards)) {{
    throw new Error(
      'cards must be ordered by worst state then app name, standalone last: ' +
        JSON.stringify(cardOrder) + ' vs ' + JSON.stringify(expectedCards),
    );
  }}
  ok(
    '2.1/1440: --ak-col-status resolves to ' + grid.capRaw + ' (' + grid.cap.toFixed(1) +
      'px), within the ' + grid.designCap.toFixed(1) + 'px design cap',
  );
  ok(
    '1440: ' + grid.cards.length + ' cards (' + cardOrder.join(' / ') +
      ') share one column grid, one page-level rate control, status column ' +
      base.statusWidth.toFixed(1) + 'px',
  );

  // 1280 with the sidebar expanded: every column of a card row stays visible,
  // the row-tail ⋯ is not clipped and the card body does not scroll
  // (webui-visual-system: 1280px 程序行完整).
  await page.setViewportSize({{ width: 1280, height: 900 }});
  const wasCollapsed = await page.evaluate(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-collapsed'),
  );
  if (wasCollapsed === 'true') {{
    await page.evaluate(() =>
      document.querySelector('ak-app').shadowRoot.querySelector('.nav-collapse').click(),
    );
    await page.waitForFunction(
      () =>
        document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-collapsed') ===
        'false',
    );
  }}
  await new Promise((r) => setTimeout(r, 150));
  const tight = await page.evaluate(() => {{
    const app = document.querySelector('ak-app');
    const dash = app.shadowRoot.querySelector('ak-dashboard');
    const cards = [...dash.shadowRoot.querySelectorAll('ak-app-card')].map((c) => {{
      const root = c.querySelector('ak-program-table').shadowRoot;
      const scroller = root.querySelector('.table-scroll');
      const card = c.shadowRoot.querySelector('.card');
      const cols = [...root.querySelectorAll('thead th')];
      const trigger = root.querySelector('tbody tr[data-program] td.ops .op-trigger');
      return {{
        heading: c.shadowRoot.querySelector('.card-title').textContent.trim(),
        cardRight: Math.round(card.getBoundingClientRect().right),
        lastColRight: Math.round(cols[cols.length - 1].getBoundingClientRect().right),
        opsRight: trigger ? Math.round(trigger.getBoundingClientRect().right) : null,
        scrolls: scroller.scrollWidth > scroller.clientWidth + 1,
      }};
    }});
    return {{
      cards,
      navCollapsed: app.shadowRoot.querySelector('nav').getAttribute('data-collapsed'),
      docScroll: document.documentElement.scrollWidth,
      docClient: document.documentElement.clientWidth,
    }};
  }});
  if (tight.navCollapsed !== 'false') {{
    throw new Error('the 1280 check needs the sidebar expanded, got data-collapsed=' + tight.navCollapsed);
  }}
  if (tight.docScroll > tight.docClient + 1) {{
    throw new Error(
      '1280: the page must not scroll horizontally: ' + tight.docScroll + ' > ' + tight.docClient,
    );
  }}
  for (const c of tight.cards) {{
    if (c.scrolls) throw new Error('1280: card ' + c.heading + ' scrolls inside its container');
    if (c.lastColRight > c.cardRight + 1) {{
      throw new Error(
        '1280: card ' + c.heading + ' clips its last column: ' +
          c.lastColRight + ' > ' + c.cardRight,
      );
    }}
    if (c.opsRight === null || c.opsRight > c.cardRight + 1) {{
      throw new Error('1280: card ' + c.heading + ' hides or clips the row-tail ⋯');
    }}
  }}
  ok('1280 (sidebar expanded): every card shows all 9 columns including the row-tail ⋯, no inner scroll');
  await page.setViewportSize({{ width: 1440, height: 900 }});

  // A long status reason must wrap inside the capped column instead of
  // widening it and squeezing the rest (task 2.1).
  const stability = await page.evaluate(() => {{
    const dash = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard');
    const root = dash.shadowRoot
      .querySelector('ak-app-card')
      .querySelector('ak-program-table').shadowRoot;
    const widths = () =>
      [...root.querySelectorAll('thead th')].map((th) => Math.round(th.getBoundingClientRect().width));
    const before = widths();
    const cell = root.querySelector('tbody tr[data-program] td.status');
    if (!cell) return null;
    const reason = 'long-reason-'.repeat(40);
    // Render the reason the way renderRow does: a `.note` inside the capped
    // status cell, with the full text in `title`.
    const note = document.createElement('span');
    note.className = 'note';
    note.textContent = reason;
    note.title = reason;
    cell.appendChild(note);
    const after = widths();
    const clamp = getComputedStyle(note);
    const seen = {{
      before,
      after,
      reason,
      title: note.title,
      lineClamp: (clamp.webkitLineClamp || clamp.getPropertyValue('-webkit-line-clamp') || '').trim(),
      scrollHeight: note.scrollHeight,
      clientHeight: note.clientHeight,
      noteWidth: note.getBoundingClientRect().width,
      statusWidth: root
        .querySelector('thead th[data-col="status"]')
        .getBoundingClientRect().width,
    }};
    note.remove();
    return seen;
  }});
  if (!stability) throw new Error('no status cell to probe');
  for (let i = 0; i < stability.before.length; i++) {{
    if (Math.abs(stability.before[i] - stability.after[i]) > 1) {{
      throw new Error(
        'a long status reason must not resize column ' + i + ': ' + JSON.stringify(stability),
      );
    }}
  }}
  // Truncation properties, each failing on its own single-point regression
  // (webui-visual-system: 长文本与溢出).
  if (stability.lineClamp !== '2') {{
    throw new Error(
      'the status reason must clamp at two lines, got ' + JSON.stringify(stability.lineClamp),
    );
  }}
  if (!(stability.scrollHeight > stability.clientHeight)) {{
    throw new Error(
      'the status reason must overflow its clamped box: scroll ' + stability.scrollHeight +
        'px vs client ' + stability.clientHeight + 'px',
    );
  }}
  if (stability.title !== stability.reason) {{
    throw new Error('the status reason must keep the full text in title: ' + stability.title);
  }}
  if (stability.noteWidth > stability.statusWidth + 1) {{
    throw new Error(
      'the status reason must not exceed the status column: ' +
        stability.noteWidth.toFixed(1) + 'px > ' + stability.statusWidth.toFixed(1) + 'px',
    );
  }}
  ok(
    '2.1: a long status reason clamps at ' + stability.lineClamp + ' lines inside the ' +
      stability.statusWidth.toFixed(1) + 'px column, title keeps the full text, no boundary moves',
  );

  // 1440 keeps the resident two-column frame: a 220px sticky sidebar beside
  // the content, with the narrow drawer chrome fully hidden (task 3.3).
  const wideNav = await page.evaluate(() => {{
    const root = document.querySelector('ak-app').shadowRoot;
    const nav = root.querySelector('nav');
    const main = root.querySelector('main');
    const toggle = root.querySelector('.nav-toggle');
    const navRect = nav.getBoundingClientRect();
    const mainRect = main.getBoundingClientRect();
    return {{
      navWidth: navRect.width,
      navPosition: getComputedStyle(nav).position,
      navRight: navRect.right,
      mainLeft: mainRect.left,
      mainWidth: mainRect.width,
      toggleDisplay: getComputedStyle(toggle).display,
      scrim: !!root.querySelector('.nav-scrim'),
      innerWidth: window.innerWidth,
    }};
  }});
  if (Math.abs(wideNav.navWidth - 220) > 1) {{
    throw new Error('1440: the sidebar must be the 220px column: ' + JSON.stringify(wideNav));
  }}
  if (wideNav.navPosition !== 'sticky') {{
    throw new Error('1440: the sidebar must stay resident (sticky): ' + wideNav.navPosition);
  }}
  if (Math.abs(wideNav.navRight - wideNav.mainLeft) > 1) {{
    throw new Error('1440: the content column must sit beside the sidebar: ' + JSON.stringify(wideNav));
  }}
  if (wideNav.toggleDisplay !== 'none' || wideNav.scrim) {{
    throw new Error('1440: the narrow drawer chrome must not render: ' + JSON.stringify(wideNav));
  }}
  ok('3.3: 1440 keeps the resident two-column layout (220px sidebar, no drawer chrome)');

  // -- theme three-way switch + fixed log palette (tasks 4.x / 6.3) ---------
  // A program detail page owns the log viewer; its palette must not follow
  // the console theme.
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/app/alpha/program/web');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-program-detail');
    return !!view?.shadowRoot?.querySelector('ak-log-viewer');
  }});
  // The theme switch lives in the console-info popup now (brand-info-popup
  // D5): every interaction opens that popup, uses the segment, and closes it
  // again so the page underneath (the log viewer here) is untouched.
  const openInfo = async () => {{
    await page.evaluate(() => {{
      document.querySelector('ak-app')?.shadowRoot?.querySelector('.info-btn')?.click();
    }});
    await page.waitForFunction(
      () =>
        !!document
          .querySelector('ak-app')
          ?.shadowRoot?.querySelector('ak-info-dialog')
          ?.shadowRoot?.querySelector('dialog[open]'),
    );
  }};
  const closeInfo = async () => {{
    await page.keyboard.press('Escape');
    await page.waitForFunction(
      () => !document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-info-dialog'),
    );
  }};
  const clickTheme = async (mode) => {{
    await openInfo();
    await page.evaluate((m) => {{
      document
        .querySelector('ak-app')
        ?.shadowRoot?.querySelector('ak-info-dialog')
        ?.shadowRoot?.querySelector('.theme-btn[data-mode="' + m + '"]')
        ?.click();
    }}, mode);
    await page.waitForFunction(
      (m) =>
        document
          .querySelector('ak-app')
          ?.shadowRoot?.querySelector('ak-info-dialog')
          ?.shadowRoot?.querySelector('.theme-btn[data-mode="' + m + '"]')
          ?.getAttribute('aria-pressed') === 'true',
      mode,
    );
    await closeInfo();
  }};
  const readTheme = async () => {{
    const viewer = await page.evaluate(() => {{
      const app = document.querySelector('ak-app');
      const view = app?.shadowRoot
        ?.querySelector('ak-program-detail')
        ?.shadowRoot?.querySelector('ak-log-viewer');
      return {{
        palette: view?.getAttribute('data-log-palette') ?? null,
        viewerBg: view ? getComputedStyle(view).backgroundColor : null,
      }};
    }});
    await openInfo();
    const state = await page.evaluate(() => {{
      const app = document.querySelector('ak-app');
      const dlg = app?.shadowRoot?.querySelector('ak-info-dialog')?.shadowRoot;
      return {{
        pressed: [...(dlg?.querySelectorAll('.theme-btn') ?? [])]
          .filter((b) => b.getAttribute('aria-pressed') === 'true')
          .map((b) => b.dataset.mode),
        darkClass: document.documentElement.classList.contains('wa-dark'),
        stored: localStorage.getItem('ak:theme'),
      }};
    }});
    await closeInfo();
    return {{ ...state, palette: viewer.palette, viewerBg: viewer.viewerBg }};
  }};
  const themeInitial = await readTheme();
  await clickTheme('dark');
  const themeDark = await readTheme();
  if (!themeDark.darkClass) throw new Error('dark mode must set the wa-dark class');
  if (themeDark.stored !== 'dark') throw new Error('the dark choice must persist: ' + themeDark.stored);
  await clickTheme('light');
  const themeLight = await readTheme();
  if (themeLight.darkClass) throw new Error('light mode must clear the wa-dark class');
  if (themeLight.stored !== 'light') throw new Error('the light choice must persist: ' + themeLight.stored);
  if (!themeInitial.palette) throw new Error('the program detail rendered no log viewer');
  if (themeLight.palette !== themeInitial.palette) {{
    throw new Error(
      'the log palette must not follow the console theme: ' +
        themeLight.palette + ' vs ' + themeInitial.palette,
    );
  }}
  if (themeLight.viewerBg !== themeInitial.viewerBg) {{
    throw new Error(
      'the log surface colour must not follow the console theme: ' +
        themeLight.viewerBg + ' vs ' + themeInitial.viewerBg,
    );
  }}
  ok('theme: dark/light apply instantly, persist, and leave the log palette fixed');

  // Reload: the persisted choice survives a fresh page (pre-paint re-applies
  // it, so the shell mounts already in light mode).
  await page.reload();
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app')?.shadowRoot?.querySelector('.info-btn'),
  );
  // The pressed state is only observable inside the popup now, so reopen it
  // and read the segment after the reload.
  const afterReload = await readTheme();
  if (
    JSON.stringify(afterReload.pressed) !== JSON.stringify(['light']) ||
    afterReload.darkClass ||
    afterReload.stored !== 'light'
  ) {{
    throw new Error('the theme choice must survive a reload: ' + JSON.stringify(afterReload));
  }}
  await clickTheme('system');
  ok('theme: the choice survives a reload and system mode follows the OS again');

  // -- first paint: a persisted mode is applied before the first paint -------
  // A fresh context has no session and no shell state, so this is the only
  // place the pre-paint class decision is observable; a flip after the first
  // paint is exactly the flash the requirement forbids.
  for (const [mode, scheme] of [
    ['light', 'light'],
    ['dark', 'light'],
    ['system', 'dark'],
  ]) {{
    const ctx = await browser.newContext({{
      colorScheme: scheme,
      viewport: {{ width: 1280, height: 800 }},
    }});
    await ctx.addInitScript((m) => {{
      try {{
        localStorage.setItem('ak:theme', m);
      }} catch {{}}
    }}, mode);
    await ctx.addInitScript(() => {{
      window.__themeFlips = [];
      const attach = (el) => {{
        window.__themeAttached = true;
        new MutationObserver(() => {{
          window.__themeFlips.push({{ t: performance.now(), dark: el.classList.contains('wa-dark') }});
        }}).observe(el, {{ attributes: true, attributeFilter: ['class'] }});
      }};
      if (document.documentElement) attach(document.documentElement);
      else {{
        const mo = new MutationObserver(() => {{
          if (document.documentElement) {{
            mo.disconnect();
            attach(document.documentElement);
          }}
        }});
        mo.observe(document, {{ childList: true, subtree: true }});
      }}
    }});
    const p = await ctx.newPage();
    await p.goto(LAUNCH_URL);
    // The theme entry is the brand info icon: the segment itself only exists
    // while the popup is open, so the shell must be scrubbed for this hook.
    await p.waitForFunction(() =>
      !!document.querySelector('ak-app')?.shadowRoot?.querySelector('.info-btn'),
    );
    // The first paint can lag the shell mount, so wait for a real paint entry
    // before judging: measured against an empty list the no-flip assertion
    // would be vacuous. Interval polling keeps this independent of rAF.
    await p.waitForFunction(
      () => performance.getEntriesByType('paint').length > 0,
      null,
      {{ timeout: 15_000, polling: 100 }},
    );
    const paint = await p.evaluate(() => ({{
      paints: performance.getEntriesByType('paint').map((e) => e.startTime),
      flips: window.__themeFlips,
      attached: window.__themeAttached === true,
      dark: document.documentElement.classList.contains('wa-dark'),
    }}));
    await ctx.close();
    const expectDark = mode === 'dark' || (mode === 'system' && scheme === 'dark');
    if (!paint.attached) {{
      throw new Error('first paint: the class observer never attached: ' + JSON.stringify(paint));
    }}
    if (paint.dark !== expectDark) {{
      throw new Error(
        'first paint: stored ' + mode + ' on a ' + scheme + ' OS must resolve to dark=' +
          expectDark + ': ' + JSON.stringify(paint),
      );
    }}
    if (paint.paints.length === 0) {{
      throw new Error(
        'first paint: no paint entry, the no-flash assertion would be vacuous: ' + JSON.stringify(paint),
      );
    }}
    const firstPaint = Math.min(...paint.paints);
    const late = paint.flips.filter((f) => f.t > firstPaint);
    if (late.length > 0) {{
      throw new Error(
        'first paint: the theme flipped after the first paint (' + firstPaint.toFixed(1) + 'ms): ' +
          JSON.stringify(late),
      );
    }}
  }}
  ok('first paint: a persisted light/dark/system mode lands before the first paint (no flash)');

  // -- narrow navigation drawer (tasks 3.1 / 3.3 / 6.3) --------------------
  await page.setViewportSize({{ width: 390, height: 800 }});
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() => {{
    const dash = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard');
    return !!dash?.shadowRoot?.querySelector('ak-program-table');
  }});
  const narrowNav = await page.evaluate(() => {{
    const root = document.querySelector('ak-app').shadowRoot;
    const nav = root.querySelector('nav');
    const main = root.querySelector('main');
    const toggle = root.querySelector('.nav-toggle');
    const bar = root.querySelector('ak-overview-bar')?.shadowRoot?.querySelector('.bar');
    const items = [...(bar?.querySelectorAll('.item') ?? [])].map((el) => {{
      const value = el.querySelector('.v');
      return {{
        cls: el.className,
        text: value?.textContent?.trim() ?? '',
        valueScrollWidth: value?.scrollWidth ?? 0,
        valueClientWidth: value?.clientWidth ?? 0,
      }};
    }});
    return {{
      innerWidth: window.innerWidth,
      docScrollWidth: document.documentElement.scrollWidth,
      docClientWidth: document.documentElement.clientWidth,
      navOpen: nav.getAttribute('data-nav-open'),
      toggleDisplay: getComputedStyle(toggle).display,
      toggleHeight: toggle.getBoundingClientRect().height,
      mainWidth: main.getBoundingClientRect().width,
      items,
    }};
  }});
  if (narrowNav.navOpen !== 'false') throw new Error('390: the drawer must start collapsed');
  if (narrowNav.toggleDisplay === 'none' || narrowNav.toggleHeight <= 0) {{
    throw new Error('390: the drawer toggle must be visible: ' + JSON.stringify(narrowNav));
  }}
  if (Math.abs(narrowNav.mainWidth - narrowNav.innerWidth) > 1) {{
    throw new Error('390: the content column must fill the viewport: ' + JSON.stringify(narrowNav));
  }}
  if (narrowNav.docScrollWidth > narrowNav.docClientWidth + 1) {{
    throw new Error('390: the page must not gain a horizontal scrollbar: ' + JSON.stringify(narrowNav));
  }}
  for (const item of narrowNav.items) {{
    if (!item.text) throw new Error('390: overview bar item ' + item.cls + ' is blank');
    if (item.valueScrollWidth > item.valueClientWidth + 1) {{
      throw new Error('390: overview bar value ' + item.cls + ' is truncated');
    }}
  }}
  ok('3.3: 390 full-width content, no horizontal scroll, every overview bar metric whole');

  // The toggle must open on a real Enter key press (task 3.2) exactly once.
  // The button's keydown handler preventDefaults the native activation, so a
  // double-trigger regression would open and immediately close the drawer.
  await page.evaluate(() => {{
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.focus();
  }});
  const toggleFocused = await page.evaluate(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.matches(':focus'),
  );
  if (!toggleFocused) throw new Error('390: the nav toggle must be focusable');
  await page.keyboard.press('Enter');
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'true',
  );
  await new Promise((r) => setTimeout(r, 250));
  const enterOpen = await page.evaluate(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open'),
  );
  if (enterOpen !== 'true') {{
    throw new Error('390: Enter must not toggle the drawer twice, ended ' + enterOpen);
  }}
  ok('3.3: Enter on the focused nav toggle opens the drawer exactly once');
  await page.keyboard.press('Escape');
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'false',
  );
  const enterEscFocus = await page.evaluate(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.matches(':focus'),
  );
  if (!enterEscFocus) throw new Error('390: Esc must return focus to the nav toggle');
  ok('3.3: the Enter-opened drawer closes on Esc and hands focus back to the toggle');

  const navState = () =>
    page.evaluate(() => {{
      const root = document.querySelector('ak-app').shadowRoot;
      const tree = root.querySelector('ak-console-tree');
      return {{
        open: root.querySelector('nav').getAttribute('data-nav-open'),
        scrim: !!root.querySelector('.nav-scrim'),
        treeHeight: tree ? tree.getBoundingClientRect().height : 0,
        hrefs: [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])].map((a) =>
          a.getAttribute('href'),
        ),
      }};
    }});
  const clickToggle = () =>
    page.evaluate(() => {{
      document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.click();
    }});
  await clickToggle();
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'true',
  );
  const opened = await navState();
  if (!opened.scrim || !(opened.treeHeight > 0)) {{
    throw new Error('the drawer must open as an overlay with a scrim: ' + JSON.stringify(opened));
  }}
  if (!opened.hrefs.includes('/app/alpha')) {{
    throw new Error('the drawer must list every app: ' + JSON.stringify(opened.hrefs));
  }}
  ok('the drawer opens over the content and lists every app/program');

  await page.keyboard.press('Escape');
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'false',
  );
  const escToggleFocus = await page.evaluate(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.matches(':focus'),
  );
  if (!escToggleFocus) throw new Error('Esc must return focus to the nav toggle');
  ok('Esc closes the drawer and returns focus to the toggle');

  await clickToggle();
  await page.waitForFunction(
    () => !!document.querySelector('ak-app').shadowRoot.querySelector('.nav-scrim'),
  );
  await page.evaluate(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-scrim')?.click(),
  );
  await page.waitForFunction(
    () => !document.querySelector('ak-app').shadowRoot.querySelector('.nav-scrim'),
  );
  ok('clicking the scrim closes the drawer');

  await clickToggle();
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'true',
  );
  await page.evaluate(() => {{
    const tree = document.querySelector('ak-app').shadowRoot.querySelector('ak-console-tree');
    [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])]
      .find((a) => a.getAttribute('href') === '/app/alpha')
      ?.click();
  }});
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'false',
  );
  await page.waitForFunction(
    () => !!document.querySelector('ak-app').shadowRoot.querySelector('ak-app-overview'),
  );
  const inter = await page.evaluate(() => {{
    const root = document.querySelector('ak-app').shadowRoot;
    const outlet = root.querySelector('.outlet');
    const rect = outlet.getBoundingClientRect();
    return {{
      scrim: !!root.querySelector('.nav-scrim'),
      outletVisible: rect.width > 0 && rect.height > 0,
      pointerEvents: getComputedStyle(outlet).pointerEvents,
    }};
  }});
  if (inter.scrim || !inter.outletVisible || inter.pointerEvents === 'none') {{
    throw new Error('the content column must be interactive after the drawer closes: ' + JSON.stringify(inter));
  }}
  // A real click on a program row still navigates (the drawer left no blocker).
  const selected = await page.evaluate(() => {{
    const view = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview');
    const td = view?.shadowRoot
      ?.querySelector('ak-program-table')
      ?.shadowRoot?.querySelector('tbody tr[data-program] td.status');
    const tr = td?.closest('tr');
    td?.click();
    return tr?.getAttribute('data-program') ?? null;
  }});
  if (!selected) throw new Error('the app overview rendered no program row to click');
  await page.waitForFunction(
    (p) => location.pathname.includes('/program/') && location.pathname.endsWith('/' + p),
    selected,
  );
  ok('selecting a node navigates, closes the drawer and leaves the content interactive');

  // -- independent review: cross-route grid, resolved cap, drawer coverage ---
  // Read-only integration assertions added by the 3c review. They measure the
  // live DOM and the same /api/overview projection the console consumes.
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() =>
    [
      ...(document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard')
        ?.shadowRoot?.querySelectorAll('ak-app-card') ?? []),
    ].some(
      (c) =>
        (c.querySelector('ak-program-table')?.shadowRoot?.querySelectorAll('tbody tr[data-program]')
          ?.length ?? 0) > 0,
    ),
  );
  const readGrid = () =>
    page.evaluate(() => {{
      const app = document.querySelector('ak-app');
      const view =
        app.shadowRoot.querySelector('ak-dashboard') ||
        app.shadowRoot.querySelector('ak-app-overview');
      const cards = [...view.shadowRoot.querySelectorAll('ak-app-card')];
      const card = cards[0];
      const root = card.querySelector('ak-program-table').shadowRoot;
      const cs = getComputedStyle(document.documentElement);
      // Resolve the token the component actually reads, not a hard-coded rem.
      const raw = cs.getPropertyValue('--ak-col-status').trim();
      const rootFont = parseFloat(cs.fontSize);
      const num = parseFloat(raw);
      const cap = raw.endsWith('rem') ? num * rootFont : num;
      return {{
        cardApp: card.shadowRoot.querySelector('.card').getAttribute('data-app'),
        lefts: [...root.querySelectorAll('thead th')].map((th) =>
          Math.round(th.getBoundingClientRect().left),
        ),
        widths: [...root.querySelectorAll('thead th')].map((th) =>
          Math.round(th.getBoundingClientRect().width),
        ),
        labels: [...root.querySelectorAll('thead th')].map((th) =>
          (th.textContent ?? '').trim(),
        ),
        // Column identity, so a positional comparison below is provably
        // between the same-named columns rather than two unrelated indices.
        cols: [...root.querySelectorAll('thead th')].map((th) =>
          th.getAttribute('data-col'),
        ),
        statusWidth: root
          .querySelector('thead th[data-col="status"]')
          .getBoundingClientRect().width,
        capRaw: raw,
        cap: cap,
        cardRates: root.querySelectorAll('ak-rate-window').length,
        cardCount: cards.length,
        tableCount: view.shadowRoot.querySelectorAll('ak-program-table').length,
        pageRates: view.shadowRoot.querySelectorAll('ak-rate-window').length,
      }};
    }});
  const dashGrid = await readGrid();
  // Every card is one table, and the one rate control is page-level
  // (webui-ui: 单一速率窗口控件).
  if (dashGrid.cardCount < 1 || dashGrid.tableCount !== dashGrid.cardCount) {{
    throw new Error(
      'the overview must render one table per card: ' +
        JSON.stringify({{ cards: dashGrid.cardCount, tables: dashGrid.tableCount }}),
    );
  }}
  if (dashGrid.pageRates !== 1) {{
    throw new Error(
      'the overview must carry exactly one page-level rate control covering every card, saw ' +
        dashGrid.pageRates,
    );
  }}
  if (dashGrid.cardRates !== 0) {{
    throw new Error('a card body must not carry its own rate control');
  }}
  if (!(dashGrid.cap > 0)) {{
    throw new Error('could not resolve --ak-col-status: ' + JSON.stringify(dashGrid.capRaw));
  }}
  if (dashGrid.statusWidth > dashGrid.cap + 1) {{
    throw new Error(
      'the status column must stay within the resolved --ak-col-status (' +
        dashGrid.cap.toFixed(1) + 'px from ' + dashGrid.capRaw + '), got ' +
        dashGrid.statusWidth.toFixed(1) + 'px',
    );
  }}
  if (dashGrid.labels.includes('应用')) {{
    throw new Error('the dashboard must not render an 应用 column: ' + JSON.stringify(dashGrid.labels));
  }}
  ok(
    'review: ' + dashGrid.cardCount + ' cards, one page-level rate control, status column ' +
      dashGrid.statusWidth.toFixed(1) + 'px ≤ resolved ' + dashGrid.capRaw + ' (' +
      dashGrid.cap.toFixed(1) + 'px), no 应用 column',
  );

  // The same-named columns must not move between the dashboard and an app
  // overview (webui-visual-system: 程序表列宽跨路由一致).
  const compareApp = await page.evaluate(() => {{
    const cards = [
      ...document.querySelector('ak-app').shadowRoot.querySelector('ak-dashboard')
        .shadowRoot.querySelectorAll('ak-app-card'),
    ];
    for (const c of cards) {{
      const app = c.shadowRoot.querySelector('.card').getAttribute('data-app');
      if (app && app !== 'standalone') return app;
    }}
    return null;
  }});
  if (!compareApp) throw new Error('the dashboard rendered no app card to compare against');
  await page.evaluate((app) => {{
    history.pushState({{}}, '', '/app/' + encodeURIComponent(app));
    window.dispatchEvent(new PopStateEvent('popstate'));
  }}, compareApp);
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview')
      ?.shadowRoot?.querySelector('ak-app-card')
      ?.querySelector('ak-program-table'),
  );
  const appGrid = await readGrid();
  if (appGrid.cardApp !== compareApp) {{
    throw new Error('the app overview must render the selected app card, got ' + appGrid.cardApp);
  }}
  if (JSON.stringify(dashGrid.cols) !== JSON.stringify(appGrid.cols)) {{
    throw new Error(
      'the two routes must render the same columns in the same order: ' +
        JSON.stringify(dashGrid.cols) + ' vs ' + JSON.stringify(appGrid.cols),
    );
  }}
  if (appGrid.lefts.length !== dashGrid.lefts.length) {{
    throw new Error(
      'the two routes must render the same column count: ' +
        dashGrid.lefts.length + ' vs ' + appGrid.lefts.length,
    );
  }}
  for (let i = 0; i < dashGrid.lefts.length; i++) {{
    if (Math.abs(dashGrid.lefts[i] - appGrid.lefts[i]) > 1) {{
      throw new Error(
        'column ' + i + ' boundary moves between the dashboard and the app overview: ' +
          dashGrid.lefts[i] + ' vs ' + appGrid.lefts[i],
      );
    }}
    if (Math.abs(dashGrid.widths[i] - appGrid.widths[i]) > 1) {{
      throw new Error(
        'column ' + i + ' width moves between the dashboard and the app overview: ' +
          dashGrid.widths[i] + ' vs ' + appGrid.widths[i],
      );
    }}
  }}
  if (appGrid.labels.includes('应用')) {{
    throw new Error('the app overview must not render an 应用 column: ' + JSON.stringify(appGrid.labels));
  }}
  ok('review: dashboard and app overview resolve identical column boundaries and widths (≤1px)');

  // The narrow drawer must cover every node the projection knows about,
  // standalone records included (webui-ui: 窄屏折叠后仍可达).
  await page.setViewportSize({{ width: 390, height: 800 }});
  await page.evaluate(() => {{
    history.pushState({{}}, '', '/');
    window.dispatchEvent(new PopStateEvent('popstate'));
  }});
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-dashboard')
      ?.shadowRoot?.querySelector('ak-program-table'),
  );
  const projectedNodes = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    if (!res.ok) throw new Error('/api/overview answered ' + res.status);
    const doc = await res.json();
    const out = [];
    const apps = new Set();
    for (const p of doc.programs ?? []) {{
      if (p.standalone || !p.app) {{
        out.push('/program/' + encodeURIComponent(p.name));
      }} else {{
        apps.add(p.app);
        out.push('/app/' + encodeURIComponent(p.app) + '/program/' + encodeURIComponent(p.name));
      }}
    }}
    for (const a of apps) out.push('/app/' + encodeURIComponent(a));
    return out;
  }});
  if (projectedNodes.length === 0) {{
    throw new Error('the projection lists no node, so the drawer coverage would be vacuous');
  }}
  await page.evaluate(() => {{
    document.querySelector('ak-app').shadowRoot.querySelector('.nav-toggle')?.click();
  }});
  await page.waitForFunction(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'true',
  );
  const drawerHrefs = await page.evaluate(() => {{
    const tree = document.querySelector('ak-app').shadowRoot.querySelector('ak-console-tree');
    return [...(tree?.shadowRoot?.querySelectorAll('a') ?? [])].map((a) => a.getAttribute('href'));
  }});
  const missingNodes = projectedNodes.filter((h) => !drawerHrefs.includes(h));
  if (missingNodes.length > 0) {{
    throw new Error(
      'the narrow drawer is missing projected nodes: ' + JSON.stringify(missingNodes) +
        ' (it has ' + JSON.stringify(drawerHrefs) + ')',
    );
  }}
  ok('review: the narrow drawer covers all ' + projectedNodes.length + ' projected app/program/standalone nodes');
  await page.keyboard.press('Escape');
  await page.waitForFunction(() =>
    document.querySelector('ak-app').shadowRoot.querySelector('nav').getAttribute('data-nav-open') ===
      'false',
  );

  // The removal must be one daemon action: confirming it must not smuggle a
  // stop request in front of the remove (webui-ui: 不以先 stop 再 remove 伪装).
  // A live app is used so the daemon answers 409 and nothing is removed.
  const liveApp = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    if (!res.ok) throw new Error('/api/overview answered ' + res.status);
    const doc = await res.json();
    const live = new Set(['running', 'starting', 'backoff']);
    for (const p of doc.programs ?? []) {{
      if (!p.standalone && p.app && live.has(p.state)) return p.app;
    }}
    return null;
  }});
  if (!liveApp) {{
    throw new Error('no app with a live program: the remove/no-stop assertion would be vacuous');
  }}
  await page.setViewportSize({{ width: 1440, height: 900 }});
  await page.evaluate((app) => {{
    history.pushState({{}}, '', '/app/' + encodeURIComponent(app));
    window.dispatchEvent(new PopStateEvent('popstate'));
  }}, liveApp);
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-app-overview')
      ?.shadowRoot?.querySelector('button[data-kind="remove"]'),
  );
  let reviewRemove = 0;
  let reviewStop = 0;
  const reviewCount = (r) => {{
    if (r.method() !== 'POST') return;
    if (r.url().includes('/remove')) reviewRemove++;
    if (r.url().includes('/actions/stop')) reviewStop++;
  }};
  page.on('request', reviewCount);
  await page.evaluate(() => {{
    document.querySelector('ak-app').shadowRoot.querySelector('ak-app-overview')
      .shadowRoot.querySelector('button[data-kind="remove"]')?.click();
  }});
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app').shadowRoot.querySelector('ak-app-overview')
      .shadowRoot.querySelector('ak-confirm').shadowRoot.querySelector('.confirm-action'),
  );
  await page.evaluate(() => {{
    document.querySelector('ak-app').shadowRoot.querySelector('ak-app-overview')
      .shadowRoot.querySelector('ak-confirm').shadowRoot.querySelector('.confirm-action')?.click();
  }});
  await page.waitForFunction(() =>
    !!document.querySelector('ak-app').shadowRoot.querySelector('ak-app-overview')
      .shadowRoot.querySelector('.remove-strip'),
  );
  await new Promise((r) => setTimeout(r, 400));
  page.removeListener('request', reviewCount);
  if (reviewRemove !== 1) {{
    throw new Error('the confirmed remove must issue exactly one request, saw ' + reviewRemove);
  }}
  if (reviewStop !== 0) {{
    throw new Error('the remove flow must not smuggle a stop request, saw ' + reviewStop);
  }}
  ok('review: the confirmed remove issued one remove request and no stop request');

  // -- webui-resilience-and-log-reading 2.3: degraded banners are shell-level --
  // Record every WebSocket so the test can drop the live link and watch the
  // transport fall back to polling; the client reconnects on its own.
  await page.addInitScript(() => {{
    const Native = window.WebSocket;
    window.__akE2E = {{ block: false, sockets: [] }};
    window.WebSocket = new Proxy(Native, {{
      construct(target, args) {{
        if (window.__akE2E.block) throw new Error('ws blocked');
        const sock = new target(...args);
        window.__akE2E.sockets.push(sock);
        return sock;
      }},
    }});
  }});
  await page.reload();
  await page.waitForFunction(() => {{
    const bar = document.querySelector('ak-app')?.shadowRoot?.querySelector('ak-overview-bar');
    return !!bar?.shadowRoot?.querySelector('.bar');
  }});
  // A snapshot has landed (the brand slot reads v<version>) — only then does
  // dropping the socket degrade to polling rather than the no-data offline path.
  await page.waitForFunction(() =>
    /^v\d/.test(
      document.querySelector('ak-app')?.shadowRoot?.querySelector('.version')?.textContent?.trim() ??
        '',
    ),
  );
  const bannerModes = () =>
    page.evaluate(() =>
      [...document.querySelector('ak-app').shadowRoot.querySelectorAll('.banner')].map((b) =>
        b.getAttribute('data-mode'),
      ),
    );
  const goRoute = async (path) => {{
    await page.evaluate((p) => {{
      history.pushState({{}}, '', p);
      window.dispatchEvent(new PopStateEvent('popstate'));
    }}, path);
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r())));
  }};
  const degradedRoutes = await page.evaluate(async () => {{
    const res = await fetch('/api/overview');
    const doc = await res.json();
    const p = (doc.programs ?? []).find((x) => !x.standalone && x.app);
    if (!p) throw new Error('the projection must expose at least one app program');
    return [
      '/',
      '/app/' + encodeURIComponent(p.app),
      '/app/' + encodeURIComponent(p.app) + '/program/' + encodeURIComponent(p.name),
    ];
  }});
  page.setDefaultTimeout(30_000);
  for (const path of degradedRoutes) {{
    await goRoute(path);
    if ((await bannerModes()).length !== 0) {{
      throw new Error('no banner expected while live on ' + path);
    }}
  }}
  ok('resilience: no prompt while the socket is live on every route');
  // Drop the live link → the polling fallback raises exactly one prompt.
  await page.evaluate(() => {{
    window.__akE2E.block = true;
    window.__akE2E.sockets.forEach((s) => {{
      try {{
        s.close();
      }} catch (e) {{}}
    }});
  }});
  await page.waitForFunction(
    () =>
      document.querySelector('ak-app').shadowRoot.querySelectorAll('.banner[data-mode="poll"]')
        .length === 1,
  );
  for (const path of degradedRoutes) {{
    await goRoute(path);
    const modes = await bannerModes();
    if (modes.length !== 1 || modes[0] !== 'poll') {{
      throw new Error('one poll prompt expected on ' + path + ', got ' + JSON.stringify(modes));
    }}
  }}
  ok('resilience: exactly one poll prompt on every route while the socket is down');
  // Recovery: allow the link again; the client reconnects and the prompt clears.
  await page.evaluate(() => {{
    window.__akE2E.block = false;
  }});
  await page.waitForFunction(
    () => document.querySelector('ak-app').shadowRoot.querySelectorAll('.banner').length === 0,
  );
  for (const path of degradedRoutes) {{
    await goRoute(path);
    if ((await bannerModes()).length !== 0) {{
      throw new Error('prompt should clear after recovery on ' + path);
    }}
  }}
  ok('resilience: the prompt clears on every route once the socket recovers');

  // Nothing in this run may have raised a browser-native dialog.
  if (nativeDialogs !== 0) {{
    throw new Error('the console raised ' + nativeDialogs + ' browser-native dialog(s)');
  }}
  ok('review: zero browser-native dialogs across the whole run');
}} finally {{
  await browser.close();
}}
console.log('BROWSER PASS OK');
"###,
        webui = ws.webui_port,
        action_out = action_out_js,
        // Forward slashes: a raw Windows path would put `\x`-style escapes
        // into the JS string literal (node fs accepts `/` everywhere).
        alpha = ws
            .root
            .join("app-alpha")
            .join(DECLARATION_FILE)
            .display()
            .to_string()
            .replace('\\', "/"),
    )
}

// -- windows service pass (add-windows-service-registration) ----------------------

/// Pure decision over the raw `CheckTokenMembership` outputs, kept separate
/// from the unsafe SID plumbing so the elevation gate is unit-testable on
/// every platform (6.1). Only the Windows roundtrip calls it outside tests.
#[cfg_attr(not(windows), allow(dead_code))]
fn token_is_elevated(check_ok: i32, is_member: i32) -> bool {
    check_ok != 0 && is_member != 0
}

#[cfg(test)]
mod elevation_tests {
    use super::token_is_elevated;

    #[test]
    fn elevation_requires_a_successful_check_and_membership() {
        assert!(token_is_elevated(1, 1), "elevated admin token");
        assert!(!token_is_elevated(1, 0), "check passed but not a member");
        assert!(!token_is_elevated(0, 1), "a failed check cannot vouch");
        assert!(!token_is_elevated(0, 0), "failed check, not a member");
    }
}

/// Windows-only SCM roundtrip support. Non-Windows builds never reference the
/// `windows-service`/`windows-sys` crates.
#[cfg(windows)]
mod win_service {
    use std::ffi::OsStr;
    use std::ptr;

    use windows_service::service::{
        ServiceAccess, ServiceActionType, ServiceFailureResetPeriod, ServiceStartType, ServiceState,
    };
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CheckTokenMembership, FreeSid, SID_IDENTIFIER_AUTHORITY,
    };
    use windows_sys::Win32::System::Services::{
        QueryServiceConfig2W, SERVICE_CONFIG_DESCRIPTION, SERVICE_DESCRIPTIONW,
    };
    use windows_sys::Win32::System::SystemServices::SECURITY_BUILTIN_DOMAIN_RID;

    use super::*;

    /// Collapse runs of whitespace so SCM read-back strings compare equal to
    /// our render regardless of incidental spacing (same rule appkeeper's own
    /// snapshot comparison uses).
    fn normalize_ws(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Read a NUL-terminated wide string handed back by the SCM.
    ///
    /// SAFETY: `ptr` must point at a valid NUL-terminated UTF-16 buffer that
    /// outlives the call (the SCM config buffers below qualify).
    unsafe fn wide_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // SAFETY: we only scan forward until the terminator inside the buffer.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` elements precede the NUL, all initialized.
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf16_lossy(slice)
    }

    /// Best-effort `sc` invocation whose outcome is deliberately ignored.
    fn sc_quiet(args: &[&str]) {
        let _ = Command::new("sc.exe")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    /// Cleanup backstop (6.3): whichever step of the roundtrip fails — or the
    /// harness dies mid-pass — never leave an `ak-xtask-e2e-*` service registered
    /// on the machine. After a successful uninstall both calls are no-ops.
    struct Scrub(String);

    impl Drop for Scrub {
        fn drop(&mut self) {
            sc_quiet(&["stop", &self.0]);
            sc_quiet(&["delete", &self.0]);
        }
    }

    /// Elevation gate (6.1): CheckTokenMembership against
    /// BUILTIN\Administrators, the same probe appkeeper's own admin check runs.
    pub(super) fn is_elevated() -> Result<bool> {
        let authority = SID_IDENTIFIER_AUTHORITY {
            Value: [0, 0, 0, 0, 0, 5], // SECURITY_NT_AUTHORITY
        };
        let mut sid = ptr::null_mut();
        // SAFETY: one-shot SID construction per the Win32 contract; the SID
        // is freed on every path below.
        let ok = unsafe {
            AllocateAndInitializeSid(
                &authority,
                2,
                SECURITY_BUILTIN_DOMAIN_RID as u32,
                0x220, // DOMAIN_ALIAS_RID_ADMINS
                0,
                0,
                0,
                0,
                0,
                0,
                &mut sid,
            )
        };
        if ok == 0 {
            bail!(
                "AllocateAndInitializeSid failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let mut member: i32 = 0;
        // SAFETY: `sid` is valid; a null token handle means the calling
        // thread's impersonation token (falling back to the process token).
        let check = unsafe { CheckTokenMembership(ptr::null_mut(), sid, &mut member) };
        // SAFETY: `sid` was allocated above and is not used afterwards.
        unsafe { FreeSid(sid) };
        Ok(super::token_is_elevated(check, member))
    }

    /// SCM roundtrip (6.2): register the daemon as a Windows service against
    /// a throwaway config (one long-running app), read every field back
    /// through the `windows-service` crate — description via raw
    /// QueryServiceConfig2W, which the crate cannot read — prove the service
    /// actually supervises the app through the control plane, then uninstall
    /// and confirm the SCM is clean again. `Scrub` guarantees no
    /// `ak-xtask-e2e-*` service survives a failure.
    pub(super) fn roundtrip(bin: &Path) -> Result<()> {
        let name = format!("ak-xtask-e2e-{}", std::process::id());
        let scrub = Scrub(name.clone());

        // Throwaway daemon workspace: its own control port, one app with one
        // long-running program. The service runs as LocalSystem, whose PATH
        // lacks the unix-toolbox shims the interactive passes rely on — pin
        // the absolute sleep path (quoted the way registry scaffolds render).
        let root = std::env::temp_dir().join(format!("ak-xtask-win-svc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("apps"))?;
        std::fs::create_dir_all(root.join("logs"))?;
        let control_socket = control_socket_in(&root);
        let ws = Workspace {
            root: root.clone(),
            control_socket,
            webui_port: 0,
        };
        let log_dir = root.join("logs").display().to_string().replace('\\', "/");
        std::fs::write(
            root.join("daemon.toml"),
            format!(
                "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nlog_level = \"warn\"\nmonitor_interval = 0.5\napp_dir = \"apps\"\n",
                socket = socket_toml_value(&ws.control_socket),
            ),
        )?;
        let sleep = find_sleep()?;
        let sleep_s = sleep.display().to_string().replace('\\', "/");
        let sleep_tok = if sleep_s.chars().any(char::is_whitespace) {
            format!("\"{sleep_s}\"")
        } else {
            sleep_s
        };
        let app_dir = root.join("app-winsvc");
        std::fs::create_dir_all(&app_dir)?;
        std::fs::write(
            app_dir.join("ak.toml"),
            format!(
                "[app]\nautostart = true\n\n[program.sleeper]\ncommand = \"{sleep_tok} 100000\"\nstartsecs = 0.2\n"
            ),
        )?;
        link_registration(&app_dir.join("ak.toml"), &root.join("apps/win.toml"))?;

        step("M1. install --name <svc> --desc e2e --now registers and starts the service");
        let out = cli(
            bin,
            &ws,
            &[
                "daemon", "install", "--name", &name, "--desc", "e2e", "--now",
            ],
        )?;
        expect(
            out.contains(&format!("service {name} installed")),
            "install reports the new service",
        )?;
        expect(
            out.contains(&format!("service {name} started")),
            "--now starts the service immediately",
        )?;

        step("M2. the registration reads back through the windows-service crate");
        let mgr = ServiceManager::local_computer(None::<&OsStr>, ServiceManagerAccess::CONNECT)?;
        let service = mgr.open_service(
            &name,
            ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS,
        )?;
        let cfg = service.query_config()?;
        // binpath: the exact render appkeeper computes, whitespace-normalized on
        // both sides. The exe is canonicalized in the install child
        // (current_exe + canonicalize), mirrored here with bin.canonicalize().
        let exe = bin.canonicalize().context("resolve the daemon exe path")?;
        let conf = std::path::absolute(ws.config_arg())?;
        let expected_binpath = format!(
            "\"{}\" daemon start --service {name} --config \"{}\"",
            exe.display(),
            conf.display()
        );
        expect(
            normalize_ws(&cfg.executable_path.to_string_lossy()) == normalize_ws(&expected_binpath),
            "binpath reads back exactly as rendered (exe + daemon start --service + --config)",
        )?;
        expect(
            cfg.start_type == ServiceStartType::AutoStart,
            "start type reads back as AutoStart",
        )?;
        let failure = service.get_failure_actions()?;
        expect(
            matches!(
                failure.reset_period,
                ServiceFailureResetPeriod::After(d) if d.as_secs() == 86400
            ),
            "failure counter resets after 24h",
        )?;
        let actions = failure.actions.unwrap_or_default();
        expect(
            actions.len() == 1
                && actions[0].action_type == ServiceActionType::Restart
                && actions[0].delay == Duration::from_millis(3000),
            "an abnormal exit restarts the service after 3s",
        )?;
        // The crate has no description getter: SERVICE_CONFIG_DESCRIPTION via
        // raw windows-sys, the same two-step sized query appkeeper uses.
        let handle = service.raw_handle();
        let mut desc_size: u32 = 0;
        unsafe {
            QueryServiceConfig2W(
                handle,
                SERVICE_CONFIG_DESCRIPTION,
                ptr::null_mut(),
                0,
                &mut desc_size,
            );
        };
        expect(desc_size > 0, "the service carries a description")?;
        let mut dbuf = vec![0u8; desc_size as usize];
        let ok = unsafe {
            QueryServiceConfig2W(
                handle,
                SERVICE_CONFIG_DESCRIPTION,
                dbuf.as_mut_ptr(),
                dbuf.len() as u32,
                &mut desc_size,
            )
        };
        if ok == 0 {
            bail!(
                "cannot query service description: {}",
                std::io::Error::last_os_error()
            );
        }
        let desc = unsafe { &*(dbuf.as_ptr() as *const SERVICE_DESCRIPTIONW) };
        let description = unsafe { wide_to_string(desc.lpDescription) };
        expect(description == "e2e", "description reads back as \"e2e\"")?;

        step("M3. the service reaches RUNNING and supervises the test app");
        let mut running = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if service.query_status()?.current_state == ServiceState::Running {
                running = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        expect(running, "service state reaches RUNNING")?;
        // The control plane of the service-hosted daemon proves the binpath
        // works end to end: sleeper must come up with a live pid.
        let mut supervised = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(body) = api(&ws, "/v1/status") {
                let v: serde_json::Value = serde_json::from_str(&body)?;
                if let Some(p) = v["programs"]
                    .as_array()
                    .and_then(|ps| ps.iter().find(|p| p["name"] == "sleeper"))
                    && p["state"] == "running"
                    && p["pid"].as_u64().unwrap_or(0) > 0
                {
                    supervised = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        expect(
            supervised,
            "the service-hosted daemon reports sleeper running (pid) on the control plane",
        )?;

        step("M4. uninstall removes it; a second uninstall is a no-op");
        let out = cli(bin, &ws, &["daemon", "uninstall", "--name", &name])?;
        expect(
            out.contains(&format!("service {name} uninstalled")),
            "uninstall reports the removed service",
        )?;
        match mgr.open_service(&name, ServiceAccess::QUERY_STATUS) {
            Err(windows_service::Error::Winapi(e))
                if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) =>
            {
                expect(true, "the service is gone from the SCM")?
            }
            Ok(_) => bail!("service {name} still exists after uninstall"),
            Err(e) => return Err(e).context("cannot re-open service after uninstall"),
        }
        let out = cli(bin, &ws, &["daemon", "uninstall", "--name", &name])?;
        expect(
            out.contains(&format!("service {name} is not installed")),
            "the second uninstall is an idempotent no-op",
        )?;
        drop(scrub);
        Ok(())
    }
}

/// Windows service SCM roundtrip (6.2/6.3) behind a non-admin warn+skip gate
/// (6.1): the pass leaves the SCM untouched from an unelevated shell instead
/// of failing the run.
#[cfg(windows)]
fn windows_service_pass(bin: &Path) -> Result<()> {
    step("M. windows service: install --now → read-back → supervised app → uninstall");
    let elevated = match win_service::is_elevated() {
        Ok(v) => v,
        Err(e) => {
            println!(
                "    note: elevation check failed ({e:#}) — skipping the windows service roundtrip"
            );
            return Ok(());
        }
    };
    if !elevated {
        println!("    note: non-admin shell — skipping the windows service roundtrip");
        return Ok(());
    }
    win_service::roundtrip(bin)
}

// -- app identity (app-id-name-desc) ---------------------------------------------

/// Run the CLI from inside a directory (the `compose .` shape addresses the
/// current directory, so the scenarios need a real cwd, not a path argument).
fn cli_in_dir(bin: &Path, ws: &Workspace, dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .current_dir(dir)
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?} in {}", args, dir.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        bail!(
            "appkeeper {:?} in {} failed ({}): {}{}",
            args,
            dir.display(),
            out.status,
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(stdout)
}

/// Same as [`cli_in_dir`] but expects failure: (success, exit code, output).
fn cli_try_in_dir(
    bin: &Path,
    ws: &Workspace,
    dir: &Path,
    args: &[&str],
) -> Result<(bool, i32, String)> {
    let out = Command::new(bin)
        .arg("--config")
        .arg(ws.config_arg())
        .current_dir(dir)
        .args(args)
        .output()
        .with_context(|| format!("run appkeeper {:?} in {}", args, dir.display()))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((
        out.status.success(),
        out.status.code().unwrap_or(-1),
        combined,
    ))
}

/// Display columns of a prefix (East Asian wide characters count 2), used to
/// assert that CJK labels do not shift the following columns.
fn display_width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            let cp = c as u32;
            let wide = (0x1100..=0x115f).contains(&cp)
                || (0x2e80..=0xa4cf).contains(&cp)
                || (0xac00..=0xd7a3).contains(&cp)
                || (0xf900..=0xfaff).contains(&cp)
                || (0xfe30..=0xfe4f).contains(&cp)
                || (0xff00..=0xff60).contains(&cp)
                || (0xffe0..=0xffe6).contains(&cp)
                || (0x20000..=0x3fffd).contains(&cp);
            if wide { 2 } else { 1 }
        })
        .sum()
}

/// Display columns before `needle` on a rendered table line.
fn prefix_width(line: &str, needle: &str) -> Result<usize> {
    let at = line
        .find(needle)
        .with_context(|| format!("no {needle:?} in {line:?}"))?;
    Ok(display_width(&line[..at]))
}

/// Poll `/v1/pending` until one of its `errors` entries contains every needle.
fn wait_pending_errors(ws: &Workspace, needles: &[&str]) -> Result<usize> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
        let errors: Vec<String> = v
            .get("errors")
            .and_then(|e| e.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if errors.iter().any(|e| needles.iter().all(|n| e.contains(n))) {
            return Ok(errors.len());
        }
        if Instant::now() > deadline {
            bail!("pending errors never carried {needles:?}: {errors:?}");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Poll `/v1/status` until the named program's description matches `want`
/// (`program_desc`, falling back to the owning record's `description`).
fn wait_projected_desc(ws: &Workspace, program: &str, want: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let v: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
        let row = v["programs"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["name"] == program));
        let shown = row
            .and_then(|p| {
                p.get("program_desc")
                    .and_then(|d| d.as_str())
                    .or_else(|| p.get("description").and_then(|d| d.as_str()))
            })
            .map(str::to_string);
        if shown.as_deref() == Some(want) {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("{program} description never became {want:?}: {shown:?}");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Inject an `[app] desc` into a declaration without touching a single byte of
/// the `[program.*]` content: the browser pass needs the description in the
/// projection, but a rewritten program definition would surface as pending and
/// break the script's "no pending initially" precondition.
fn inject_app_desc(text: &str, desc: &str) -> String {
    fn is_app_header(trimmed: &str) -> bool {
        trimmed == "[app]" || trimmed.starts_with("[app] ") || trimmed.starts_with("[app]#")
    }
    fn toml_string(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
    let keys = format!("desc = {}\n", toml_string(desc));
    let has_app = text.lines().any(|l| is_app_header(l.trim()));
    let mut out = String::with_capacity(text.len() + keys.len() + 8);
    let mut in_app = false;
    let mut inserted = false;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        let trimmed = bare.trim();
        if trimmed.starts_with('[') {
            in_app = is_app_header(trimmed);
            if !has_app && !inserted && trimmed.starts_with("[program.") {
                out.push_str("[app]\n");
                out.push_str(&keys);
                out.push('\n');
                inserted = true;
            }
            if in_app {
                // Drop a previous injection so the key never duplicates; the
                // rest of the table stays as-is.
                out.push_str(line);
                if !line.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&keys);
                inserted = true;
                continue;
            }
        }
        if in_app && trimmed.starts_with("desc =") {
            continue;
        }
        out.push_str(line);
    }
    if !inserted {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("[app]\n");
        out.push_str(&keys);
    }
    out
}

/// app-id-name-desc task 6.2 ①–⑨, on its own isolated workspace (own daemon,
/// registry and console port) so it cannot disturb the browser pass fixtures.
fn identity_pass(bin: &Path) -> Result<()> {
    step("ID. app identity: id / name / desc across config, CLI, ps and the projection");
    let ws = setup_workspace("identity")?;
    let daemon = spawn_daemon(bin, &ws)?;
    let result = identity_scenarios(bin, &ws);
    let mut daemon = daemon;
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

fn identity_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    let apps = ws.root.join("apps");
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let write_app = |dir_name: &str, body: &str| -> Result<PathBuf> {
        let dir = ws.root.join(dir_name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(DECLARATION_FILE), body)?;
        Ok(dir)
    };
    let read = |p: &Path| -> Result<String> { Ok(std::fs::read_to_string(p)?) };

    let alpha_pid = wait_running(ws, "web")?;

    // -- ID1 name pins identity ---------------------------------------------
    step(
        "ID1. a declared [app] name pins the identity; a conflicting --name is refused with zero side effects",
    );
    let conflict = write_app(
        "conflict-dir",
        "[app]\nname = \"conflict-a\"\n\n[program.cf_a]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let conflict_body = read(&conflict.join(DECLARATION_FILE))?;
    let conflict_file = conflict.join(DECLARATION_FILE);
    let conflict_file_s = conflict_file.to_string_lossy().replace('\\', "/");
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["compose", "up", "-f", &conflict_file_s, "--name", "other"],
    )?;
    expect(
        !ok && code != 0,
        &format!(
            "`compose up --name` conflicting with the declared name exits non-zero, got {code}: {combined:?}"
        ),
    )?;
    expect(
        combined.contains("conflict-a") && combined.contains("other"),
        &format!("the refusal names the declared and the explicit name: {combined:?}"),
    )?;
    expect(
        !apps.join("other.toml").exists() && !apps.join("conflict-a.toml").exists(),
        "no registration link was created",
    )?;
    expect(
        read(&conflict.join(DECLARATION_FILE))? == conflict_body,
        "the deployment file is untouched",
    )?;
    let (ok, code, combined) =
        cli_try_in_dir(bin, ws, &conflict, &["compose", ".", "--name", "other"])?;
    expect(
        !ok && code != 0,
        &format!(
            "`compose . --name` conflicting with the declared name exits non-zero, got {code}: {combined:?}"
        ),
    )?;
    expect(
        combined.contains("conflict-a") && combined.contains("other"),
        &format!("the compose . refusal names both names: {combined:?}"),
    )?;
    expect(
        !apps.join("other.toml").exists() && !apps.join("conflict-a.toml").exists(),
        "the compose . refusal created no link",
    )?;
    expect(
        pid_of(ws, "web")? == Some(alpha_pid),
        "the existing program (alpha web) was not stopped or restarted",
    )?;

    // -- ID2 declared name is the default ------------------------------------
    step("ID2. the declared [app] name is the default app name (`compose .` and `compose up`)");
    let out = cli_in_dir(bin, ws, &conflict, &["compose", "."])?;
    expect(
        out.contains("app[conflict-a] registered"),
        &format!("`compose .` registers the declared name: {out:?}"),
    )?;
    expect(
        apps.join("conflict-a.toml").is_file(),
        "the registration link uses the declared name",
    )?;
    let up = write_app(
        "up-shop-v2",
        "[app]\nname = \"shop-up\"\ndesc = \"面向顾客\"\n\n[program.up_a]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\ndesc = \"订单接口\"\n",
    )?;
    let up_s = up
        .join(DECLARATION_FILE)
        .to_string_lossy()
        .replace('\\', "/");
    let out = cli(bin, ws, &["compose", "up", "-f", &up_s])?;
    expect(
        out.contains("app[shop-up] registered"),
        &format!("`compose up` registers the declared name: {out:?}"),
    )?;
    expect(
        apps.join("shop-up.toml").is_file(),
        "the compose up snapshot lives under the declared name",
    )?;
    let snapshot = read(&apps.join("shop-up.toml"))?;
    expect(
        snapshot.contains("name = \"shop-up\"")
            && snapshot.contains("desc = \"面向顾客\"")
            && snapshot.contains("desc = \"订单接口\""),
        &format!("the declaration keys land in the record: {snapshot:?}"),
    )?;
    expect(
        !snapshot.contains("id = ") && !snapshot.contains("description"),
        &format!("the retired `id`/`description` keys are never written: {snapshot:?}"),
    )?;

    // -- ID3 compose flags land in the deployment [app] table ----------------
    step(
        "ID3. `compose --name/--desc` land in the deployment [app]; `--id` is retired and a display-style name points at desc",
    );
    let flag_dir = write_app(
        "flag-dir",
        "[program.flag_p]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let out = cli_in_dir(
        bin,
        ws,
        &flag_dir,
        &[
            "compose",
            ".",
            "--name",
            "shop-flag",
            "--desc",
            "面向顾客的 Web 前端",
        ],
    )?;
    expect(
        out.contains("app[shop-flag] registered") && out.contains("面向顾客的 Web 前端"),
        &format!("the report names the app and its desc: {out:?}"),
    )?;
    let flag_file = flag_dir.join(DECLARATION_FILE);
    let flag_text = read(&flag_file)?;
    expect(
        flag_text.contains("name = \"shop-flag\"")
            && flag_text.contains("desc = \"面向顾客的 Web 前端\""),
        &format!("the identity keys landed in [app]: {flag_text:?}"),
    )?;
    expect(
        !flag_text.contains("id = ") && !flag_text.contains("description"),
        &format!("the retired keys are never written: {flag_text:?}"),
    )?;
    // `compose --id` is refused before clap with the --name successor.
    let (ok, code, combined) =
        cli_try_in_dir(bin, ws, &flag_dir, &["compose", ".", "--id", "shop-flag"])?;
    expect(
        !ok && code == 2 && combined.contains("--name"),
        &format!("`compose --id` exits 2 with a --name hint, got {code}: {combined:?}"),
    )?;
    // A display-name-style declared name is rejected with the desc hint.
    let disp_dir = write_app(
        "display-dir",
        "[app]\nname = \"商城前台\"\n\n[program.disp_p]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let disp_file = disp_dir.join(DECLARATION_FILE);
    let (ok, code, combined) = cli_try(bin, ws, &["validate", disp_file.to_str().unwrap()])?;
    expect(
        !ok && code == 1,
        &format!("`validate` rejects a display-style name (exit 1), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("商城前台")
            && combined.contains("display-dir")
            && combined.contains("desc"),
        &format!("the error compares the name with the record and points at desc: {combined:?}"),
    )?;

    // -- ID4 executable scaffold always writes name -------------------------
    step("ID4. the executable scaffold always writes `name` and the given `desc`");
    let out = cli(
        bin,
        ws,
        &[
            "compose",
            &sleep_s,
            "--name",
            "scaf-a",
            "--desc",
            "脚手架说明",
        ],
    )?;
    expect(
        out.contains("app[scaf-a]"),
        &format!("the scaffold report names the app: {out:?}"),
    )?;
    let scaffold = read(&apps.join("scaf-a.toml"))?;
    expect(
        scaffold.contains("name = \"scaf-a\"") && scaffold.contains("desc = \"脚手架说明\""),
        &format!("the scaffold always carries name and the given desc: {scaffold:?}"),
    )?;
    expect(
        !scaffold.contains("id = "),
        &format!("the scaffold never writes the retired id: {scaffold:?}"),
    )?;

    // -- ID5 run: --name/--desc, standalone table only, adhoc rejects -------
    step(
        "ID5. `run --name/--desc` writes the program table only; `run --id` is retired; adhoc records reject id/name",
    );
    let (ok, code, combined) = cli_try(
        bin,
        ws,
        &["run", "--id", "legacy", "--", &sleep_s, "100000"],
    )?;
    expect(
        !ok && code == 2 && combined.contains("--name"),
        &format!("`run --id` exits 2 with a --name hint, got {code}: {combined:?}"),
    )?;
    let out = cli(
        bin,
        ws,
        &[
            "run",
            "--",
            &sleep_s,
            "100000",
            "--name",
            "adhoc-desc",
            "--desc",
            "本机采集代理",
        ],
    )?;
    expect(
        out.contains("adhoc-desc") && out.contains("started"),
        &format!("`run --name --desc` registers and starts: {out:?}"),
    )?;
    wait_running(ws, "adhoc-desc")?;
    let adhoc_text = read(&apps.join("adhoc/adhoc-desc.toml"))?;
    expect(
        adhoc_text.contains("desc = \"本机采集代理\""),
        &format!("the standalone record carries the desc: {adhoc_text:?}"),
    )?;
    expect(
        !adhoc_text.contains("[app]") && !adhoc_text.contains("name = "),
        &format!("`run` writes no [app] table and no identity key: {adhoc_text:?}"),
    )?;
    expect(
        adhoc_text.contains("[program.adhoc-desc]"),
        &format!("the desc lives in the program table: {adhoc_text:?}"),
    )?;
    std::fs::create_dir_all(apps.join("adhoc"))?;
    std::fs::write(
        apps.join("adhoc/adhoc-bad-id.toml"),
        "[app]\nid = \"adhoc-bad-id\"\n\n[program.adhoc_bad_id]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    std::fs::write(
        apps.join("adhoc/adhoc-bad-name.toml"),
        "[app]\nname = \"采集代理\"\n\n[program.adhoc_bad_name]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    wait_pending_errors(ws, &["adhoc-bad-id", "not an app", "only accepts `desc`"])?;
    wait_pending_errors(ws, &["adhoc-bad-name", "not an app", "only accepts `desc`"])?;
    expect(
        pid_of(ws, "adhoc_bad_id")?.is_none() && pid_of(ws, "adhoc_bad_name")?.is_none(),
        "the rejected standalone records were not loaded",
    )?;
    std::fs::remove_file(apps.join("adhoc/adhoc-bad-id.toml"))?;
    std::fs::remove_file(apps.join("adhoc/adhoc-bad-name.toml"))?;
    cli(bin, ws, &["config", "--reload"])?;

    // -- ID6 the retired [app] keys -----------------------------------------
    step(
        "ID6. `[app] description` and `[app] id` are refused with rewrites; the daemon isolates them",
    );
    let legacy_dir = write_app(
        "legacy-desc",
        "[app]\ndescription = \"演示应用\"\n\n[program.legacy_p]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let legacy_file = legacy_dir.join(DECLARATION_FILE);
    let (ok, code, combined) = cli_try(bin, ws, &["validate", legacy_file.to_str().unwrap()])?;
    expect(
        !ok && code == 1,
        &format!("`validate` rejects the old key (exit 1), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("description") && combined.contains("desc = \"演示应用\""),
        &format!("the error names the old key and the rewrite snippet: {combined:?}"),
    )?;
    link_registration(&legacy_file, &apps.join("legacy-desc.toml"))?;
    wait_pending_errors(ws, &["legacy-desc", "description", "desc = \"演示应用\""])?;
    expect(
        pid_of(ws, "web")? == Some(alpha_pid),
        "the other app (alpha web) is unaffected by the isolated detection error",
    )?;
    std::fs::remove_file(apps.join("legacy-desc.toml"))?;
    cli(bin, ws, &["config", "--reload"])?;
    // `[app] id` is refused with the record-name rewrite.
    let legacy_id_file = ws.root.join("legacy-id.toml");
    std::fs::write(
        &legacy_id_file,
        "[app]\nid = \"legacy-id\"\n\n[program.legacy_id]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\n",
    )?;
    let (ok, code, combined) = cli_try(bin, ws, &["validate", legacy_id_file.to_str().unwrap()])?;
    expect(
        !ok && code == 1,
        &format!("`validate` rejects `[app] id` (exit 1), got {code}: {combined:?}"),
    )?;
    expect(
        combined.contains("`id` was removed") && combined.contains("rewrite it as name ="),
        &format!("the error names the removed key and the rewrite: {combined:?}"),
    )?;
    let _ = std::fs::remove_file(&legacy_id_file);

    // -- settle every registration so PENDING is genuinely empty ------------
    // The scaffolded `sleep` has no args (it exits immediately), so drop it
    // instead of applying it.
    cli(bin, ws, &["remove", "scaf-a/all"])?;
    cli(bin, ws, &["apply"])?;
    wait_pending_empty(ws)?;
    wait_running(ws, "flag_p")?;
    wait_state(ws, "flag_p", "running")?;

    // -- ID7 ps APP column ---------------------------------------------------
    step(
        "ID7. `ps` shows the plain app name, DESCRIPTION falls back from program_desc to desc, CJK stays aligned",
    );
    let table = cli(bin, ws, &["ps"])?;
    let named_row = row_in(&table, "flag_p").context("no ps row for flag_p")?;
    expect(
        named_row.contains("shop-flag") && named_row.contains("面向顾客的 Web 前端"),
        &format!("the APP cell is the app name and DESCRIPTION the app desc: {table:?}"),
    )?;
    let up_row = row_in(&table, "up_a").context("no ps row for up_a")?;
    expect(
        up_row.contains("shop-up") && up_row.contains("订单接口"),
        &format!("a program desc wins over the app desc: {up_row:?}"),
    )?;
    let bare_row = table
        .lines()
        .find(|l| l.split_whitespace().next() == Some("web"))
        .context("no ps row for alpha web")?
        .to_string();
    let bare_cols: Vec<&str> = bare_row.split_whitespace().collect();
    expect(
        bare_cols.get(1) == Some(&"alpha"),
        &format!("the APP cell keeps the bare app name: {bare_row:?}"),
    )?;
    let adhoc_row = row_in(&table, "adhoc-desc").context("no ps row for adhoc-desc")?;
    let adhoc_cols: Vec<&str> = adhoc_row.split_whitespace().collect();
    expect(
        adhoc_cols.get(1) == Some(&"-"),
        &format!("a standalone program keeps the `-` APP cell: {adhoc_row:?}"),
    )?;
    expect(
        adhoc_row.contains("本机采集代理"),
        &format!("the standalone program desc fills DESCRIPTION: {adhoc_row:?}"),
    )?;
    let state_at = prefix_width(&table.lines().next().unwrap_or(""), "STATE")?;
    for row in [&named_row, &up_row, &bare_row, &adhoc_row] {
        expect(
            prefix_width(row, "running")? == state_at,
            &format!("CJK descriptions do not shift the STATE column: {row:?}"),
        )?;
    }

    // -- ID8 /v1/status and /api/overview are same-source -------------------
    step("ID8. `/v1/status` and `/api/overview` expose the same desc/program_desc projection");
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    let overview: serde_json::Value = serde_json::from_str(&web_get(ws, "/api/overview")?)?;
    for (surface, doc) in [("/v1/status", &status), ("/api/overview", &overview)] {
        let row = |name: &str| {
            doc["programs"]
                .as_array()
                .and_then(|ps| ps.iter().find(|p| p["name"] == name))
        };
        let named = row("flag_p").with_context(|| format!("{surface}: no flag_p row"))?;
        expect(
            named["app"] == "shop-flag"
                && named["program_desc"].is_null()
                && named["description"] == "面向顾客的 Web 前端",
            &format!("{surface}: the app name and desc are same-source: {named}"),
        )?;
        expect(
            named.get("app_name").is_none(),
            &format!("{surface}: the retired app_name is gone: {named}"),
        )?;
        let with_prog = row("up_a").with_context(|| format!("{surface}: no up_a row"))?;
        expect(
            with_prog["program_desc"] == "订单接口" && with_prog["description"] == "面向顾客",
            &format!("{surface}: the program desc rides beside the app desc: {with_prog}"),
        )?;
        let standalone =
            row("adhoc-desc").with_context(|| format!("{surface}: no adhoc-desc row"))?;
        expect(
            standalone["program_desc"] == "本机采集代理" && standalone["description"].is_null(),
            &format!("{surface}: a standalone program has no app desc: {standalone}"),
        )?;
    }

    // -- ID9 metadata-only edit hot-applies without pending ------------------
    step("ID9. a desc-only edit hot-applies with no pending and no restart");
    let pid_before = wait_running(ws, "flag_p")?;
    std::fs::write(
        &flag_file,
        "[program.flag_p]\ncommand = \"sleep 100000\"\nstartsecs = 0.2\ndesc = \"新程序说明\"\n\n\
         [app]\nname = \"shop-flag\"\ndesc = \"新应用说明\"\n",
    )?;
    wait_projected_desc(ws, "flag_p", "新程序说明")?;
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    let row = status["programs"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == "flag_p"))
        .context("no flag_p row after the metadata edit")?;
    expect(
        row["description"] == "新应用说明" && row["program_desc"] == "新程序说明",
        &format!("both desc layers refreshed in place: {row}"),
    )?;
    let pending: serde_json::Value = serde_json::from_str(&api(ws, "/v1/pending")?)?;
    expect(
        pending["programs"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(true),
        &format!("a desc-only edit produces no pending: {pending}"),
    )?;
    expect(
        pid_of(ws, "flag_p")? == Some(pid_before),
        "the program pid is unchanged by the desc refresh",
    )?;
    let table = cli(bin, ws, &["ps"])?;
    let row = row_in(&table, "flag_p").context("no ps row after the desc edit")?;
    expect(
        row.contains("新程序说明"),
        &format!("`ps` reflects the refreshed program desc: {row:?}"),
    )?;
    Ok(())
}

// -- entry ----------------------------------------------------------------------

// -- process sandbox (add-process-sandbox 4.2) ------------------------------
//
// The Linux pass is capability-gated on purpose: a host without Landlock or
// a delegated cgroup must print NOT RUN for the kernel behaviours, never
// pretend they passed. Configuration rejection and the cgroup refusal path
// still run there. The user program is a tiny statically linked C probe, so
// the file whitelist does not have to carry a dynamic loader or libc paths.

/// One self-contained probe. Modes:
/// - `abi` prints `abi <N>` (or `unavailable <errno>`),
/// - `file-suite <ro> <rw> <rw2> <outside> <outside-probe>` runs the r/rw
///   whitelist matrix and exits non-zero on a mismatch,
/// - `marker <path>` writes after exec (used by the `file = []` case),
/// - `cgroup-tree <marker> <pids> <secs>` writes the marker, forks, and writes
///   both pids to a file. The file (not stdout) is the signal: the log pump
///   holds a lone silent burst until the next line, so a polled file is prompt
///   and reliable,
/// - `hold <secs>` keeps the program alive for apply/stop scenarios.
#[cfg(target_os = "linux")]
const SANDBOX_PROBE_C: &str = r#"#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#ifndef SYS_landlock_create_ruleset
#define SYS_landlock_create_ruleset 444
#endif

static int ok_read(const char *p) {
    int fd = open(p, O_RDONLY);
    if (fd < 0) return 0;
    char b[64];
    ssize_t n = read(fd, b, sizeof b);
    close(fd);
    return n >= 0;
}
static int ok_write(const char *p) {
    int fd = open(p, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd < 0) return 0;
    ssize_t n = write(fd, "data", 4);
    close(fd);
    return n == 4;
}
static int ok_append(const char *p) {
    int fd = open(p, O_WRONLY | O_APPEND);
    if (fd < 0) return 0;
    ssize_t n = write(fd, "more", 4);
    close(fd);
    return n == 4;
}
static int ok_truncate(const char *p) {
    int fd = open(p, O_WRONLY | O_TRUNC);
    if (fd < 0) return 0;
    close(fd);
    return 1;
}
static int ok_rename(const char *a, const char *b) { return rename(a, b) == 0; }
static int ok_unlink(const char *p) { return unlink(p) == 0; }
static int ok_rmdir(const char *p) { return rmdir(p) == 0; }
static int ok_mkdir(const char *p) { return mkdir(p, 0755) == 0; }
static int ok_exec(const char *p) {
    pid_t pid = fork();
    if (pid < 0) return 0;
    if (pid == 0) {
        execl(p, p, "hold", "0", (char *)NULL);
        _exit(127);
    }
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) return 0;
    return WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
static void check(const char *tag, int got, int want, int *bad) {
    printf("check %s %s\n", tag, got == want ? "ok" : "mismatch");
    if (got != want) (*bad)++;
}
static void file_suite(int argc, char **argv) {
    if (argc != 7) {
        printf("suite failed usage\n");
        exit(64);
    }
    const char *ro = argv[2], *rw = argv[3], *rw2 = argv[4];
    const char *outside = argv[5], *outside_probe = argv[6];
    char ro_input[512], ro_denied[512], rw_out[512], rw_ren[512];
    char rw2_moved[512], outside_write[512], rw_sub[512], ro_nested[512];
    snprintf(ro_input, sizeof ro_input, "%s/input", ro);
    snprintf(ro_denied, sizeof ro_denied, "%s/denied", ro);
    snprintf(rw_out, sizeof rw_out, "%s/output", rw);
    snprintf(rw_ren, sizeof rw_ren, "%s/renamed", rw);
    snprintf(rw2_moved, sizeof rw2_moved, "%s/moved", rw2);
    snprintf(outside_write, sizeof outside_write, "%s/outside-write", outside);
    snprintf(rw_sub, sizeof rw_sub, "%s/subdir", rw);
    snprintf(ro_nested, sizeof ro_nested, "%s/nested/child", ro);
    int bad = 0;
    check("read-ro", ok_read(ro_input), 1, &bad);
    check("create-rw", ok_write(rw_out), 1, &bad);
    check("append-rw", ok_append(rw_out), 1, &bad);
    check("truncate-rw", ok_truncate(rw_out), 1, &bad);
    check("rename-samedir-rw", ok_rename(rw_out, rw_ren), 1, &bad);
    check("rename-crossdir-rw", ok_rename(rw_ren, rw2_moved), 1, &bad);
    check("unlink-rw", ok_unlink(rw2_moved), 1, &bad);
    check("mkdir-rw", ok_mkdir(rw_sub), 1, &bad);
    check("rmdir-rw", ok_rmdir(rw_sub), 1, &bad);
    check("create-nested-rw", ok_write(ro_nested), 1, &bad);
    check("write-ro-denied", ok_write(ro_denied), 0, &bad);
    check("truncate-ro-denied", ok_truncate(ro_input), 0, &bad);
    check("rename-ro-denied", ok_rename(ro_input, ro_denied), 0, &bad);
    check("write-outside-denied", ok_write(outside_write), 0, &bad);
    check("exec-outside-denied", ok_exec(outside_probe), 0, &bad);
    fprintf(stderr, "stderr-alive\n");
    if (bad == 0) {
        printf("suite ok\n");
        fflush(stdout);
        sleep(3);
        exit(0);
    }
    printf("suite failed %d\n", bad);
    fflush(stdout);
    exit(3);
}
static void write_marker(const char *path) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd < 0) {
        perror("marker");
        exit(70);
    }
    write(fd, "executed", 8);
    close(fd);
}
static void cgroup_tree(const char *marker, const char *pids, const char *secs) {
    write_marker(marker);
    pid_t pid = fork();
    if (pid < 0) {
        exit(71);
    }
    if (pid == 0) {
        sleep((unsigned)strtoul(secs, NULL, 10));
        _exit(0);
    }
    /* The parent writes both pids after the fork: the harness can compare the
       two /proc/<pid>/cgroup records from outside the sandbox. */
    char text[128];
    snprintf(text, sizeof text, "self-pid %ld\nchild-pid %ld\n",
             (long)getpid(), (long)pid);
    int fd = open(pids, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd >= 0) {
        write(fd, text, strlen(text));
        close(fd);
    }
    int status = 0;
    waitpid(pid, &status, 0);
}
/// Touch more memory than the leaf allows, so the cgroup OOM killer takes the
/// process before it can finish. Prints a start marker (before any fault) and
/// a done marker that must never appear when the limit works.
static void memhog(const char *mb) {
    size_t bytes = (size_t)strtoull(mb, NULL, 10) * 1024u * 1024u;
    char *p = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) {
        perror("mmap");
        exit(72);
    }
    printf("memhog start %zu\n", bytes);
    fflush(stdout);
    for (size_t i = 0; i < bytes; i += 4096) p[i] = (char)(i >> 12);
    printf("memhog done\n");
    fflush(stdout);
    sleep(5);
}
int main(int argc, char **argv) {
    if (argc < 2) return 64;
    if (strcmp(argv[1], "abi") == 0) {
        long r = syscall(SYS_landlock_create_ruleset, NULL, 0, 1);
        if (r < 0) {
            printf("unavailable %d\n", errno);
            return 1;
        }
        printf("abi %ld\n", r);
        return 0;
    }
    if (strcmp(argv[1], "file-suite") == 0) {
        file_suite(argc, argv);
        return 0;
    }
    if (strcmp(argv[1], "hold") == 0 && argc >= 3) {
        sleep((unsigned)strtoul(argv[2], NULL, 10));
        return 0;
    }
    if (strcmp(argv[1], "marker") == 0 && argc >= 3) {
        write_marker(argv[2]);
        return 0;
    }
    if (strcmp(argv[1], "cgroup-tree") == 0 && argc >= 5) {
        cgroup_tree(argv[2], argv[3], argv[4]);
        return 0;
    }
    if (strcmp(argv[1], "memhog") == 0 && argc >= 3) {
        memhog(argv[2]);
        return 0;
    }
    return 64;
}
"#;

/// Run the sandbox acceptance scenarios. On non-Linux the only reachable
/// contract is the explicit rejection of `sandbox`, so that branch checks it
/// instead of printing a blanket NOT RUN.
fn sandbox_pass(bin: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        sandbox_linux_pass(bin)
    }
    #[cfg(not(target_os = "linux"))]
    {
        sandbox_non_linux_pass(bin)
    }
}

#[cfg(not(target_os = "linux"))]
fn sandbox_non_linux_pass(bin: &Path) -> Result<()> {
    step("SB. process sandbox on a non-Linux host: the table is rejected");
    let ws = setup_pass_workspace("sandbox", "sb", "[app]\n")?;
    let cfg = ws.root.join("sandbox-reject.toml");
    std::fs::write(
        &cfg,
        "[app]\n\n[program.sb-cfg]\ncommand = \"true\"\nsandbox = {}\n",
    )?;
    let cfg_s = cfg.to_string_lossy().to_string();
    let result = (|| -> Result<()> {
        let (ok, _code, combined) = cli_try(bin, &ws, &["validate", &cfg_s])?;
        expect(
            !ok,
            &format!("`sandbox = {{}}` fails validate: {combined:?}"),
        )?;
        expect(
            combined.contains("only supported on Linux"),
            &format!("the error says the table is Linux-only: {combined:?}"),
        )?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

#[cfg(target_os = "linux")]
struct SandboxPaths {
    probe: PathBuf,
    tools: PathBuf,
    ro: PathBuf,
    rw: PathBuf,
    rw2: PathBuf,
    /// Deliberately outside every whitelisted root: writes and execs there
    /// must be denied.
    outside: PathBuf,
    outside_probe: PathBuf,
    marker_empty: PathBuf,
    marker_cg: PathBuf,
    /// `cgroup-tree` writes both pids here once the process tree exists.
    pids_cg: PathBuf,
}

#[cfg(target_os = "linux")]
fn sandbox_make_paths(ws: &Workspace) -> Result<SandboxPaths> {
    let root = &ws.root;
    let tools = root.join("sandbox-tools");
    let ro = root.join("sandbox-ro");
    let rw = root.join("sandbox-rw");
    let rw2 = root.join("sandbox-rw2");
    for dir in [&tools, &ro, &rw, &rw2] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::create_dir_all(ro.join("nested"))?;
    let outside = std::env::temp_dir().join(format!("ak-sandbox-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside)?;
    Ok(SandboxPaths {
        probe: tools.join("probe"),
        tools,
        ro,
        rw,
        rw2,
        outside_probe: outside.join("probe-outside"),
        outside,
        marker_empty: root.join("sandbox-marker-empty"),
        marker_cg: root.join("sandbox-marker-cg"),
        pids_cg: root.join("sandbox-pids-cg"),
    })
}

#[cfg(target_os = "linux")]
fn sandbox_build_probe(paths: &SandboxPaths, ws: &Workspace) -> Option<PathBuf> {
    let src = ws.root.join("sandbox-probe.c");
    std::fs::write(&src, SANDBOX_PROBE_C).ok()?;
    let out = Command::new("cc")
        .arg("-O2")
        .arg("-static")
        .arg("-o")
        .arg(&paths.probe)
        .arg(&src)
        .output()
        .ok()?;
    if !out.status.success() {
        eprintln!(
            "NOT RUN: cc cannot build a static probe (no cc or no static libc): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        return None;
    }
    Some(paths.probe.clone())
}

#[cfg(target_os = "linux")]
fn sandbox_app_toml(p: &SandboxPaths) -> String {
    format!(
        r#"[app]
name = "sb"
desc = "sandbox e2e"

[program.sb-file]
command = "{probe}"
args = ["file-suite", "{ro}", "{rw}", "{rw2}", "{outside}", "{outside_probe}"]
startsecs = 0.1
startretries = 0
restart = "no"
sandbox = {{ file = ["{ro}:r", "{ro}/nested:rw", "{rw}:rw", "{rw2}:rw", "{tools}:r"] }}

[program.sb-empty]
command = "{probe}"
args = ["marker", "{marker_empty}"]
startsecs = 0.1
startretries = 0
restart = "no"
sandbox = {{ file = [] }}

[program.sb-cg]
command = "{probe}"
args = ["cgroup-tree", "{marker_cg}", "{pids_cg}", "30"]
startsecs = 0.1
startretries = 0
restart = "no"
sandbox = {{ cpu = 1, mem = "64MB" }}

[program.sb-cg-oom]
command = "{probe}"
args = ["memhog", "256"]
startsecs = 0.0
startretries = 5
restart = "always"
restart_backoff = 0.1
max_restart_backoff = 0.3
sandbox = {{ mem = "32MB" }}

[program.sb-apply]
command = "{probe}"
args = ["hold", "30"]
startsecs = 0.1
startretries = 0
restart = "no"
sandbox = {{ file = ["{tools}:r"] }}  # apply-v1
"#,
        probe = p.probe.display(),
        ro = p.ro.display(),
        rw = p.rw.display(),
        rw2 = p.rw2.display(),
        outside = p.outside.display(),
        outside_probe = p.outside_probe.display(),
        tools = p.tools.display(),
        marker_empty = p.marker_empty.display(),
        marker_cg = p.marker_cg.display(),
        pids_cg = p.pids_cg.display(),
    )
}

#[cfg(target_os = "linux")]
fn sandbox_fallback_toml() -> String {
    format!(
        "[app]\n\n[program.sb-cg]\ncommand = \"sleep\"\nargs = [\"30\"]\nstartsecs = 0.1\n\
         startretries = 0\nrestart = \"no\"\nsandbox = {{ cpu = 1, mem = \"64MB\" }}\n"
    )
}

#[cfg(target_os = "linux")]
fn sandbox_wait_log(path: &Path, needle: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(needle) {
            return Ok(text);
        }
        if Instant::now() > deadline {
            bail!(
                "{} never contained {needle:?} within {timeout:?}: {text:?}",
                path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(target_os = "linux")]
fn sandbox_landlock_abi(probe: &Path) -> Option<i64> {
    let out = Command::new(probe).arg("abi").output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines().find_map(|line| {
        line.strip_prefix("abi ")
            .and_then(|v| v.trim().parse().ok())
    })
}

#[cfg(target_os = "linux")]
fn sandbox_pid_from_log(text: &str, tag: &str) -> Option<u32> {
    text.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next() == Some(tag) {
            fields.next().and_then(|v| v.parse().ok())
        } else {
            None
        }
    })
}

#[cfg(target_os = "linux")]
fn sandbox_cgroup_of_pid(pid: u32) -> Result<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .with_context(|| format!("read /proc/{pid}/cgroup"))?;
    let line = text
        .lines()
        .find(|line| line.starts_with("0::"))
        .ok_or_else(|| anyhow!("no unified cgroup record for pid {pid}: {text:?}"))?;
    Ok(line.trim_start_matches("0::").to_string())
}

#[cfg(target_os = "linux")]
fn sandbox_last_exit(ws: &Workspace, program: &str) -> Result<String> {
    let (code, body) = socket_get(&ws.control_socket, &format!("/v1/programs/{program}"))?;
    if code == 404 {
        return Ok(String::new());
    }
    let v: serde_json::Value = serde_json::from_str(&body)?;
    Ok(v.get("last_exit")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string())
}

/// Evaluate the branch rule (D4/6.1) from this harness's own cgroup — the
/// daemon inherits it, so this predicts the landing point. Returns the branch
/// path, or the nearest-first per-level reasons when nothing qualifies.
/// Deliberately read-only: the daemon performs the actual creation.
#[cfg(target_os = "linux")]
fn sandbox_branch_probe() -> std::result::Result<PathBuf, String> {
    let proc = std::fs::read_to_string("/proc/self/cgroup")
        .map_err(|e| format!("read /proc/self/cgroup: {e}"))?;
    let relative = proc
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or_else(|| "no unified cgroup record".to_string())?;
    let root = Path::new("/sys/fs/cgroup");
    let daemon = root.join(relative.trim_start_matches('/'));
    let mut levels = Vec::new();
    let mut current = daemon.parent();
    while let Some(dir) = current {
        if !dir.starts_with(root) {
            break;
        }
        let procs = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
        let subtree =
            std::fs::read_to_string(dir.join("cgroup.subtree_control")).unwrap_or_default();
        let enabled: Vec<String> = subtree
            .split_whitespace()
            .filter(|token| !token.starts_with('-'))
            .map(|token| token.trim_start_matches('+').to_string())
            .collect();
        let mut reasons = Vec::new();
        if !procs.trim().is_empty() {
            reasons.push("has member processes".to_string());
        }
        let missing: Vec<String> = ["cpu", "memory"]
            .iter()
            .filter(|required| !enabled.iter().any(|present| present == *required))
            .map(|required| format!("+{required}"))
            .collect();
        if !missing.is_empty() {
            let listing = if enabled.is_empty() {
                "empty".to_string()
            } else {
                enabled.join(" ")
            };
            reasons.push(format!(
                "missing {} (cgroup.subtree_control lists: {listing})",
                missing.join(" ")
            ));
        }
        if !sandbox_dir_writable_by_self(dir) {
            reasons.push("not writable by this process".to_string());
        }
        if reasons.is_empty() {
            return Ok(dir.join("ak-sandbox"));
        }
        levels.push(format!("{}: {}", dir.display(), reasons.join(" / ")));
        if dir == root {
            break;
        }
        current = dir.parent();
    }
    Err(format!(
        "no ancestor can host the \"ak-sandbox\" branch (nearest first): {}",
        levels.join("; ")
    ))
}

/// Mirror of the sandbox's read-only writability check: directory mode against
/// our effective uid and groups. Root bypasses the bits.
#[cfg(target_os = "linux")]
fn sandbox_dir_writable_by_self(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(dir) else {
        return false;
    };
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return false;
    };
    let mut euid = 0u32;
    let mut egid = 0u32;
    let mut groups = Vec::new();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            euid = rest
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Gid:") {
            egid = rest
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Groups:") {
            groups = rest
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
        }
    }
    if euid == 0 {
        return true;
    }
    let shift = if euid == meta.uid() {
        6
    } else if meta.gid() == egid || groups.contains(&meta.gid()) {
        3
    } else {
        0
    };
    (meta.mode() >> shift) & 0o3 == 0o3
}

#[cfg(target_os = "linux")]
fn sandbox_linux_pass(bin: &Path) -> Result<()> {
    let ws = setup_pass_workspace("sandbox", "sb", "[app]\n")?;
    let result = sandbox_linux_body(bin, &ws);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

#[cfg(target_os = "linux")]
fn sandbox_linux_body(bin: &Path, ws: &Workspace) -> Result<()> {
    sandbox_config_checks(bin, ws)?;
    let paths = sandbox_make_paths(ws)?;
    let probe = sandbox_build_probe(&paths, ws);
    if let Some(probe) = &probe {
        std::fs::copy(probe, &paths.outside_probe)?;
    }
    std::fs::write(paths.ro.join("input"), "sandbox-input")?;
    let app = ws.root.join("app-pass").join(DECLARATION_FILE);
    match &probe {
        Some(_) => std::fs::write(&app, sandbox_app_toml(&paths))?,
        None => std::fs::write(&app, sandbox_fallback_toml())?,
    }
    let mut daemon = spawn_daemon(bin, ws)?;
    // Probe the same rule the daemon uses (D4/6.1). The daemon inherits our
    // cgroup, so this is the landing point it will pick; the actual lifecycle
    // below is still the authority.
    let branch = sandbox_branch_probe();
    match &branch {
        Ok(path) => println!("    cgroup branch candidate: {}", path.display()),
        Err(reasons) => println!("    cgroup branch unavailable: {reasons}"),
    }
    let mut lifecycle_ran = false;
    let result = (|| -> Result<()> {
        match &probe {
            Some(probe) => {
                lifecycle_ran = sandbox_kernel_scenarios(bin, ws, probe, &paths)?;
            }
            None => {
                step("SB2. file/exec scenarios: NOT RUN (no static C probe available)");
                sandbox_cgroup_capability_only(bin, ws)?;
            }
        }
        Ok(())
    })();
    let stopped = result.is_ok();
    shutdown_daemon(ws, &mut daemon);
    // The branch is released after the daemon stopped every program and reaped
    // its leaves; a failed run may legitimately leave it for diagnosis.
    if stopped
        && lifecycle_ran
        && let Ok(branch) = &branch
    {
        let deadline = Instant::now() + Duration::from_secs(5);
        while branch.exists() {
            if Instant::now() > deadline {
                bail!(
                    "the ak-sandbox branch {} survived daemon shutdown",
                    branch.display()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("    branch cleaned: {}", branch.display());
    }
    let _ = std::fs::remove_dir_all(&paths.outside);
    result
}

#[cfg(target_os = "linux")]
fn sandbox_config_checks(bin: &Path, ws: &Workspace) -> Result<()> {
    step("SB1. sandbox config validation (runs without kernel capabilities)");
    let dir = ws.root.join("sandbox-cfg");
    std::fs::create_dir_all(&dir)?;
    let write = |name: &str, body: &str| -> Result<PathBuf> {
        let path = dir.join(name);
        std::fs::write(&path, body)?;
        Ok(path)
    };
    let valid_dir = ws.root.display().to_string();
    let valid = format!(
        "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = {{ file = [\"{valid_dir}:r\"] }}\n"
    );
    for (name, body, what) in [
        (
            "ok-none.toml",
            "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\n".to_string(),
            "no sandbox table",
        ),
        (
            "ok-empty.toml",
            "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = {}\n".to_string(),
            "sandbox = {}",
        ),
        (
            "ok-resource.toml",
            "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { cpu = 0.5, mem = \"16MB\" }\n".to_string(),
            "cpu/mem",
        ),
        ("ok-file.toml", valid, "an existing directory as :r"),
    ] {
        let path = write(name, &body)?;
        let path_s = path.to_string_lossy().to_string();
        cli(bin, ws, &["validate", &path_s])
            .with_context(|| format!("{what} must validate"))?;
        println!("    ok: {what} validates");
    }

    let bad = |name: &str, body: String| -> Result<PathBuf> { write(name, &body) };
    let cases: Vec<(&str, PathBuf, &str)> = vec![
        (
            "cpu = 0",
            bad(
                "bad-cpu.toml",
                "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { cpu = 0 }\n".to_string(),
            )?,
            "cpu",
        ),
        (
            "mem = \"0\"",
            bad(
                "bad-mem.toml",
                "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { mem = \"0\" }\n".to_string(),
            )?,
            "mem",
        ),
        (
            "a missing directory",
            bad(
                "bad-file-missing.toml",
                "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { file = [\"/nonexistent-ak-e2e:r\"] }\n".to_string(),
            )?,
            "file",
        ),
        (
            "a relative directory",
            bad(
                "bad-file-relative.toml",
                "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { file = [\"relative/dir:r\"] }\n".to_string(),
            )?,
            "file",
        ),
        (
            "an unknown field",
            bad(
                "bad-unknown.toml",
                "[app]\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\nsandbox = { network = [] }\n".to_string(),
            )?,
            "unknown field",
        ),
        (
            "sandbox on [app]",
            bad(
                "bad-default.toml",
                "[app]\nsandbox = { cpu = 1 }\n\n[program.sb-cfg]\ncommand = \"sleep 1\"\n".to_string(),
            )?,
            "only supported on [program.*]",
        ),
    ];
    for (what, path, needle) in cases {
        let path_s = path.to_string_lossy().to_string();
        let (ok, _code, combined) = cli_try(bin, ws, &["validate", &path_s])?;
        expect(!ok, &format!("{what} fails validate: {combined:?}"))?;
        expect(
            combined.contains(needle),
            &format!("{what} names {needle:?}: {combined:?}"),
        )?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sandbox_kernel_scenarios(
    bin: &Path,
    ws: &Workspace,
    probe: &Path,
    paths: &SandboxPaths,
) -> Result<bool> {
    match sandbox_landlock_abi(probe) {
        Some(abi) if abi >= 3 => {
            step(&format!(
                "SB2. Landlock ABI {abi}: r/rw whitelist incl. nested override, exec before user code, log capture"
            ));
            let (ok, code, combined) = cli_try(bin, ws, &["start", "sb", "sb-file"])?;
            expect(
                ok,
                &format!("sb-file starts under Landlock ABI {abi}: {combined:?} (code {code})"),
            )?;
            let out_log = ws.root.join("logs/sb-file.out.log");
            let err_log = ws.root.join("logs/sb-file.err.log");
            let text = sandbox_wait_log(&out_log, "suite ", Duration::from_secs(10))?;
            expect(
                text.contains("suite ok"),
                &format!("the r/rw whitelist matrix matches the spec: {text:?}"),
            )?;
            expect(
                !text.contains("mismatch"),
                &format!("no whitelist check mismatched: {text:?}"),
            )?;
            let err = sandbox_wait_log(&err_log, "stderr-alive", Duration::from_secs(5))?;
            expect(
                err.contains("stderr-alive"),
                "stderr still lands in the managed log",
            )?;
            cli(bin, ws, &["stop", "sb", "sb-file"])?;
            wait_state_in(ws, "sb-file", &["stopped", "exited", "fatal"])?;

            let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-empty"])?;
            wait_state_in(ws, "sb-empty", &["fatal", "stopped", "exited"])?;
            expect(
                !paths.marker_empty.exists(),
                &format!("file = [] blocks exec before user code: {out:?}"),
            )?;
            let last = sandbox_last_exit(ws, "sb-empty")?;
            expect(
                last.contains("sandbox") || last.contains("Permission denied"),
                &format!("the file = [] refusal is reported: {last:?}"),
            )?;

            sandbox_apply_scenario(bin, ws, paths)?;
            sandbox_cgroup_scenario(bin, ws, paths)
        }
        Some(abi) => {
            step(&format!(
                "SB2. Landlock ABI {abi} is below 3: file scenarios NOT RUN; refusal path checked"
            ));
            let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-file"])?;
            wait_state_in(ws, "sb-file", &["fatal", "stopped"])?;
            let last = sandbox_last_exit(ws, "sb-file")?;
            expect(
                last.contains("sandbox") || out.contains("sandbox"),
                &format!("a file limit without ABI 3 refuses to start: {last:?} {out:?}"),
            )?;
            sandbox_cgroup_scenario(bin, ws, paths)
        }
        None => {
            step("SB2. Landlock unavailable: file scenarios NOT RUN; refusal path checked");
            let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-file"])?;
            wait_state_in(ws, "sb-file", &["fatal", "stopped"])?;
            let last = sandbox_last_exit(ws, "sb-file")?;
            expect(
                last.to_lowercase().contains("landlock")
                    || last.contains("sandbox")
                    || out.to_lowercase().contains("landlock"),
                &format!("a file limit without Landlock refuses to start: {last:?} {out:?}"),
            )?;
            sandbox_cgroup_scenario(bin, ws, paths)
        }
    }
}

#[cfg(target_os = "linux")]
fn sandbox_apply_scenario(bin: &Path, ws: &Workspace, paths: &SandboxPaths) -> Result<()> {
    step("SB3. sandbox participates in apply: a changed rule restarts and reaps the old process");
    cli(bin, ws, &["start", "sb", "sb-apply"])?;
    let pid1 = wait_running(ws, "sb-apply")?;
    let app = ws.root.join("app-pass").join(DECLARATION_FILE);
    let v1 = std::fs::read_to_string(&app)?;
    let tools = paths.tools.display().to_string();
    let ro = paths.ro.display().to_string();
    let v2 = v1.replace(
        &format!("sandbox = {{ file = [\"{tools}:r\"] }}  # apply-v1"),
        &format!("sandbox = {{ file = [\"{tools}:r\", \"{ro}:r\"] }}  # apply-v2"),
    );
    expect(v2 != v1, "the app rewrite changed the sb-apply file rule")?;
    std::fs::write(&app, v2)?;
    let out = cli(bin, ws, &["apply", "sb", "sb-apply"])?;
    expect(
        out.contains("restart"),
        &format!("apply restarts on the sandbox change: {out:?}"),
    )?;
    let pid2 = wait_running(ws, "sb-apply")?;
    expect(pid2 != pid1, "the program restarted with the new sandbox")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let old_proc = format!("/proc/{pid1}");
    while Path::new(&old_proc).exists() {
        if Instant::now() > deadline {
            bail!("the old pid {pid1} was not reaped by the restarted sandbox program");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    expect(
        !Path::new(&old_proc).exists(),
        "the old process was stopped before the new one started",
    )?;
    cli(bin, ws, &["stop", "sb", "sb-apply"])?;
    wait_state_in(ws, "sb-apply", &["stopped"])?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn sandbox_cgroup_scenario(bin: &Path, ws: &Workspace, paths: &SandboxPaths) -> Result<bool> {
    step("SB4. cgroup v2: join before exec, tree inheritance, limits read-back, stop cleanup");
    let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-cg"])?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if paths.marker_cg.exists() {
            break;
        }
        let state = state_of(ws, "sb-cg")?;
        if state == "fatal" || state == "stopped" || Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !paths.marker_cg.exists() {
        let state = state_of(ws, "sb-cg")?;
        let last = sandbox_last_exit(ws, "sb-cg")?;
        expect(
            state != "running",
            &format!(
                "an unapplicable cpu/mem limit does not keep the program running: state {state}"
            ),
        )?;
        expect(
            last.contains("sandbox"),
            &format!("the cgroup refusal names the capability: {last:?} (start said {out:?})"),
        )?;
        println!(
            "    NOT RUN: cgroup lifecycle/inheritance (no eligible branch ancestor); reasons above"
        );
        return Ok(false);
    }
    let pid = wait_running(ws, "sb-cg")?;
    let pids_deadline = Instant::now() + Duration::from_secs(5);
    let text = loop {
        let text = std::fs::read_to_string(&paths.pids_cg).unwrap_or_default();
        if sandbox_pid_from_log(&text, "self-pid").is_some()
            && sandbox_pid_from_log(&text, "child-pid").is_some()
        {
            break text;
        }
        if Instant::now() > pids_deadline {
            bail!(
                "the probe never reported its pids in {}: {text:?}",
                paths.pids_cg.display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let self_pid = sandbox_pid_from_log(&text, "self-pid")
        .ok_or_else(|| anyhow!("self-pid missing from the probe output: {text:?}"))?;
    let child_pid = sandbox_pid_from_log(&text, "child-pid")
        .ok_or_else(|| anyhow!("child-pid missing from the probe output: {text:?}"))?;
    let self_cg = sandbox_cgroup_of_pid(self_pid)?;
    let child_cg = sandbox_cgroup_of_pid(child_pid)?;
    expect(
        self_pid == pid,
        &format!("the probe pid is the managed pid: {self_pid} vs {pid}"),
    )?;
    expect(
        self_cg == child_cg,
        &format!("a derived child inherits the leaf cgroup: {self_cg:?} vs {child_cg:?}"),
    )?;
    // D4: the leaf is a child of the ak-sandbox branch, never of the daemon's
    // own cgroup. The marker before exec proves it joined before user code.
    expect(
        self_cg.contains("/ak-sandbox/ak-sb-cg-"),
        &format!(
            "the leaf is ak-<program>-<daemonpid>-<nanos> under the ak-sandbox branch: {self_cg:?}"
        ),
    )?;
    let leaf = Path::new("/sys/fs/cgroup").join(self_cg.trim_start_matches('/'));
    expect(
        leaf.is_dir(),
        &format!("the leaf exists in cgroupfs: {}", leaf.display()),
    )?;
    let cpu = std::fs::read_to_string(leaf.join("cpu.max"))?;
    expect(
        cpu.trim() == "100000 100000",
        &format!("cpu.max reads back 1 core: {cpu:?}"),
    )?;
    let mem = std::fs::read_to_string(leaf.join("memory.max"))?;
    expect(
        mem.trim() == (64u64 * 1024 * 1024).to_string(),
        &format!("memory.max reads back 64 MiB: {mem:?}"),
    )?;
    cli(bin, ws, &["stop", "sb", "sb-cg"])?;
    wait_state_in(ws, "sb-cg", &["stopped"])?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while leaf.exists() {
        if Instant::now() > deadline {
            bail!("cgroup leaf {} was not removed after stop", leaf.display());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    expect(!leaf.exists(), "the leaf is removed after stop")?;
    sandbox_cgroup_oom_scenario(bin, ws)?;
    Ok(true)
}

/// SB5: a process tree exceeding `memory.max` is killed by the cgroup OOM
/// killer and restarted by the existing policy. The probe never prints its
/// done marker; two start markers prove the restart.
#[cfg(target_os = "linux")]
fn sandbox_cgroup_oom_scenario(bin: &Path, ws: &Workspace) -> Result<()> {
    step("SB5. cgroup memory limit: OOM kill and restart");
    let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-cg-oom"])?;
    let log = ws.root.join("logs/sb-cg-oom.out.log");
    let deadline = Instant::now() + Duration::from_secs(30);
    let text = loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.matches("memhog start").count() >= 2 {
            break text;
        }
        if Instant::now() > deadline {
            let state = state_of(ws, "sb-cg-oom")?;
            let last = sandbox_last_exit(ws, "sb-cg-oom")?;
            bail!(
                "the memory-limited program was not restarted after its OOM kill: \
                 {:?}, state {state}, last exit {last:?} (start said {out:?})",
                text
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    expect(
        !text.contains("memhog done"),
        &format!("the limit stopped the allocation before it finished: {text:?}"),
    )?;
    let (code, body) = socket_get(&ws.control_socket, "/v1/programs/sb-cg-oom")?;
    expect(
        code == 200,
        &format!("the program detail is readable: {code}"),
    )?;
    let detail: serde_json::Value = serde_json::from_str(&body)?;
    let signal = detail
        .get("last_exit_signal")
        .and_then(|value| value.as_i64());
    expect(
        signal == Some(9),
        &format!("the cgroup OOM killer sent SIGKILL: {signal:?} in {detail}"),
    )?;
    cli(bin, ws, &["stop", "sb", "sb-cg-oom"])?;
    wait_state_in(ws, "sb-cg-oom", &["stopped"])?;
    println!("    ok: memory limit OOM-killed the tree and the policy restarted it");
    Ok(())
}

#[cfg(target_os = "linux")]
fn sandbox_cgroup_capability_only(bin: &Path, ws: &Workspace) -> Result<()> {
    step("SB4. cgroup capability refusal (no static probe: lifecycle NOT RUN)");
    let (_ok, _code, out) = cli_try(bin, ws, &["start", "sb", "sb-cg"])?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let state = loop {
        let state = state_of(ws, "sb-cg")?;
        if matches!(state.as_str(), "running" | "fatal" | "stopped") || Instant::now() > deadline {
            break state;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if state == "running" {
        cli(bin, ws, &["stop", "sb", "sb-cg"])?;
        println!(
            "    NOT RUN: cgroup lifecycle (delegation is present but the probe is unavailable)"
        );
        return Ok(());
    }
    let last = sandbox_last_exit(ws, "sb-cg")?;
    expect(
        last.contains("sandbox"),
        &format!("the cgroup refusal names the capability: {last:?} (start said {out:?})"),
    )?;
    println!("    NOT RUN: cgroup lifecycle (no cpu/memory delegation on this host)");
    Ok(())
}

// -- foreground run scenario group (add-foreground-run) -----------------------

fn wait_file_contains(path: &Path, needle: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(needle) {
            return Ok(text);
        }
        if Instant::now() > deadline {
            bail!(
                "timed out waiting for {needle:?} in {}: {text}",
                path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_foreground_exit(child: &mut Child, timeout: Duration) -> Result<i32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().context("poll `ak dev`")? {
            return Ok(status.code().unwrap_or(-1));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("`ak dev` did not exit within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// `ak dev` against its own throwaway project, with the daemon OFFLINE: the
/// mode must not contact it, must start a declaration that never declares
/// `restart`, must gate `depends_on`, must return 130 on SIGTERM, must pass a
/// single program's exit code through, and must leave the project untouched.
fn foreground_dev_pass(bin: &Path) -> Result<()> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-dev-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    std::fs::create_dir_all(&proj).context("create foreground project")?;
    let result = foreground_dev_scenarios(bin, &root, &proj);
    let _ = std::fs::remove_dir_all(&root);
    result
}

fn foreground_dev_scenarios(bin: &Path, root: &Path, proj: &Path) -> Result<()> {
    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    std::fs::write(
        proj.join(DECLARATION_FILE),
        format!(
            "[app]\nname = \"fgshop\"\n\n\
             [program.web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\n\n\
             [program.worker]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\ndepends_on = [\"web\"]\n"
        ),
    )?;
    let (shell, shell_flag, sep) = if cfg!(windows) {
        ("cmd", "/C", "& ")
    } else {
        ("sh", "-c", "; ")
    };
    std::fs::write(
        proj.join("single.toml"),
        format!(
            "[program.one]\ncommand = \"{shell}\"\nargs = [\"{shell_flag}\", \"echo fg-out{sep}echo port=${{PORT}}{sep}exit 3\"]\nstartsecs = 0.0\nrestart = \"no\"\n"
        ),
    )?;
    let proj_s = proj.to_string_lossy().into_owned();
    let bin_s = bin.display().to_string();

    step("FG0. `ak dev` refuses an elevated session before reading the declaration");
    if current_uid_e2e() == 0 {
        let (ok, code, combined) = cli_try_raw(bin, &["dev", proj_s.as_str(), "--no-open"])?;
        expect(
            !ok && code == 2 && combined.contains("refuses elevation"),
            &format!("euid 0 is refused with exit 2, got {code}: {combined:?}"),
        )?;
    } else if sudo_available() {
        let out = Command::new("sudo")
            .args(["-n", bin_s.as_str(), "dev", proj_s.as_str(), "--no-open"])
            .output()
            .context("run `sudo ak dev`")?;
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        expect(
            !out.status.success()
                && out.status.code() == Some(2)
                && combined.contains("refuses elevation"),
            &format!(
                "`sudo ak dev` is refused with exit 2, got {}: {combined:?}",
                out.status
            ),
        )?;
    } else {
        println!("    skip: neither root nor passwordless sudo is available");
    }

    if current_uid_e2e() == 0 {
        println!(
            "    (elevated session: functional foreground scenarios need a normal user, skipped)"
        );
        return Ok(());
    }

    #[cfg(unix)]
    {
        step("FG1. a declaration without `restart` starts; depends_on gates; SIGTERM exits 130");
        let out_path = root.join("dev.out");
        let err_path = root.join("dev.err");
        let out = std::fs::File::create(&out_path)?;
        let err = std::fs::File::create(&err_path)?;
        let mut child = Command::new(bin)
            .current_dir(proj)
            .arg("dev")
            .arg("--no-open")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .context("spawn `ak dev`")?;
        let log = wait_file_contains(&err_path, "[worker] running", Duration::from_secs(15))?;
        let web_at = log.find("[web] running");
        let worker_at = log.find("[worker] running");
        expect(
            web_at.is_some() && web_at < worker_at,
            &format!("web is promoted before its dependent starts: {log}"),
        )?;
        let pid = child.id();
        let sent = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .context("send SIGTERM to `ak dev`")?
            .success();
        expect(sent, "SIGTERM reached the foreground runner")?;
        let code = wait_foreground_exit(&mut child, Duration::from_secs(15))?;
        expect(
            code == 130,
            &format!("a signal shutdown exits 130, got {code}: {log}"),
        )?;
        let mut names: Vec<String> = std::fs::read_dir(proj)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        expect(
            names == [DECLARATION_FILE, "single.toml"],
            &format!("zero artifacts beside the declarations: {names:?}"),
        )?;
    }
    #[cfg(not(unix))]
    {
        println!("    skip: the signal scenario is unix-only (Ctrl+C is covered by cargo tests)");
    }

    step("FG2. a single program passes its exit code through and keeps stdout unprefixed");
    let out = Command::new(bin)
        .current_dir(proj)
        .args(["dev", "-f", "single.toml", "-e", "PORT=8080", "--no-open"])
        .stdin(Stdio::null())
        .output()
        .context("run `ak dev -f single.toml`")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    expect(
        out.status.code() == Some(3),
        &format!("the child's exit 3 is passed through: {out:?}"),
    )?;
    expect(
        stdout.contains("fg-out") && stdout.contains("port=8080"),
        &format!("stdout is captured raw and `-e` substituted: {stdout:?}"),
    )?;
    expect(
        !stdout.lines().any(|line| line.starts_with("[one] ")),
        &format!("single-program stdout is not prefixed: {stdout:?}"),
    )?;
    expect(
        stderr.contains("[one] starting") && stderr.contains("[one] exited"),
        &format!("lifecycle events go to stderr: {stderr:?}"),
    )?;
    {
        let mut names: Vec<String> = std::fs::read_dir(proj)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        expect(
            names == [DECLARATION_FILE, "single.toml"],
            &format!(
                "single-program default dev writes nothing beside the declarations: {names:?}"
            ),
        )?;
    }

    #[cfg(unix)]
    {
        step(
            "FG2b. `ak dev` uses a pty whenever ak's stdin+stdout are a terminal — also with `--no-webui`",
        );
        if Command::new("script")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
        {
            let pty_proj = root.join("ptyproj");
            std::fs::create_dir_all(&pty_proj).context("create the pty scenario project")?;
            let pty_decl = pty_proj.join(DECLARATION_FILE);
            std::fs::write(
                &pty_decl,
                "[program.ttyprobe]\ncommand = \"sh\"\n\
                 args = [\"-c\", \"if [ -t 0 ] && [ -t 1 ]; then echo ttyprobe=pty; else echo ttyprobe=pipe; fi; sleep 0.05\"]\n\
                 startsecs = 0.0\nrestart = \"no\"\n",
            )?;
            let decl_s = pty_decl.display().to_string();
            for (label, extra) in [("default", ""), ("--no-webui", "--no-webui")] {
                let cmd = format!(
                    "\"{}\" dev -f \"{}\" --no-open {}",
                    bin.display(),
                    decl_s,
                    extra
                );
                let (ok, combined) = run_pty(&cmd, b"")?;
                expect(
                    ok && combined.contains("ttyprobe=pty") && !combined.contains("ttyprobe=pipe"),
                    &format!(
                        "{label}: a terminal-shaped `ak dev` gives the child a pty: {combined:?}"
                    ),
                )?;
            }
            let mut names: Vec<String> = std::fs::read_dir(&pty_proj)?
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            expect(
                names == [DECLARATION_FILE],
                &format!("terminal-shaped default still writes nothing: {names:?}"),
            )?;
        } else {
            println!("    skip: util-linux `script` is unavailable for the pty-shape assertion");
        }
    }

    #[cfg(unix)]
    {
        step(
            "FG2c. Ctrl+C on the pty forwards SIGINT and reclaims the whole tree before exiting 130",
        );
        let script_available = Command::new("script")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if script_available {
            let tree_proj = root.join("treeproj");
            std::fs::create_dir_all(&tree_proj).context("create the tree scenario project")?;
            let tree_decl = tree_proj.join(DECLARATION_FILE);
            let tree_decl_s = tree_decl.display().to_string();
            let ready = tree_proj.join("ready");
            let pid_file = tree_proj.join("grandchild.pid");
            std::fs::write(
                &tree_decl,
                format!(
                    "[program.tree]\ncommand = \"sh\"\n\
                     args = [\"-c\", \"trap '' INT TERM; (trap '' INT TERM; sleep 100000) & echo $! > grandchild.pid; touch ready; while :; do sleep 0.05; done\"]\n\
                     work_dir = \"{}\"\nstartsecs = 0.0\nrestart = \"no\"\nstop_timeout = 0.4\n",
                    tree_proj.display()
                ),
            )?;
            let cmd = format!("\"{}\" dev -f \"{}\" --no-open", bin.display(), tree_decl_s);
            let started = Instant::now();
            let (code, combined) = run_pty_wait_then_ctrl_c(&cmd, &ready, Duration::from_secs(20))?;
            expect(
                code == Some(130),
                &format!("Ctrl+C exits 130, got {code:?}: {combined:?}"),
            )?;
            expect(
                started.elapsed() >= Duration::from_millis(350),
                "the stubborn tree waited for stop_timeout before being force-killed",
            )?;
            let grandchild: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;
            let alive = |pid: u32| -> bool {
                Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|status| status.success())
                    .unwrap_or(false)
            };
            expect(
                !alive(grandchild),
                &format!("grandchild {grandchild} survived Ctrl+C: {combined:?}"),
            )?;
            let direct = combined
                .split_once("[tree] starting (pid ")
                .and_then(|(_, rest)| {
                    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    digits.parse::<u32>().ok()
                });
            if let Some(direct) = direct {
                let group_alive = Command::new("kill")
                    .args(["-0", "--", &format!("-{direct}")])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|status| status.success())
                    .unwrap_or(false);
                expect(
                    !group_alive,
                    &format!("program group {direct} still has members after Ctrl+C"),
                )?;
            }
            expect(
                !tree_proj.join(".appkeeper").exists(),
                "the tree scenario wrote no log directory by default",
            )?;
        } else {
            println!("    skip: util-linux `script` is unavailable for the Ctrl+C pty assertion");
        }
    }

    step("FG3. a missing declaration and an unknown mode flag exit 2");
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty)?;
    let empty_s = empty.to_string_lossy().into_owned();
    let (ok, code, combined) = cli_try_raw(bin, &["dev", &empty_s, "--no-open"])?;
    expect(
        !ok && code == 2
            && combined.contains(DECLARATION_FILE)
            && combined.contains("does not search parent"),
        &format!("a missing declaration names the path and the lookup rule: {combined:?}"),
    )?;
    let (ok, code, combined) = cli_try_raw(bin, &["dev", "--no-open", "--restart"])?;
    expect(
        !ok && code == 2,
        &format!("a daemon-mode flag is an unknown argument (exit 2): {combined:?}"),
    )?;
    Ok(())
}

// -- add-dev-webui: the dev console end to end (task 8.2) ---------------------

/// A spawned `ak dev` with its streams on files (the bootstrap URL rides
/// stderr and must stay re-readable while the run is live).
struct DevProc {
    child: Child,
    pid: u32,
    reaped: bool,
}

impl DevProc {
    fn new(child: Child) -> Self {
        let pid = child.id();
        DevProc {
            child,
            pid,
            reaped: false,
        }
    }

    fn id(&self) -> u32 {
        self.pid
    }

    /// True while the runner is still up — a console `stop` must never end
    /// the run (the operator has to be able to `start` again).
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn wait_exit(&mut self, timeout: Duration) -> Result<i32> {
        let code = wait_foreground_exit(&mut self.child, timeout)?;
        self.reaped = true;
        Ok(code)
    }

    fn sigterm(&self) -> Result<()> {
        let sent = Command::new("kill")
            .args(["-TERM", &self.pid.to_string()])
            .status()
            .context("send SIGTERM to `ak dev`")?
            .success();
        expect(sent, "SIGTERM reached the foreground runner")
    }
}

impl Drop for DevProc {
    /// Error paths must not leak a runner (or its program): ask for the normal
    /// stop first, then force.
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let _ = Command::new("kill")
            .args(["-TERM", &self.pid.to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                self.reaped = true;
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.reaped = true;
    }
}

fn spawn_dev(
    bin: &Path,
    dir: &Path,
    args: &[&str],
    env: &[(&str, String)],
    out_path: &Path,
    err_path: &Path,
) -> Result<DevProc> {
    let out = std::fs::File::create(out_path)?;
    let err = std::fs::File::create(err_path)?;
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    for (key, value) in env {
        cmd.env(key, value);
    }
    let child = cmd.spawn().context("spawn `ak dev`")?;
    Ok(DevProc::new(child))
}

/// The bootstrap URL `ak dev` prints on stderr (`ak: dev webui: <url>`).
/// Returns `(base without a trailing slash, port, token)`.
fn parse_dev_console_url(text: &str) -> Result<(String, u16, String)> {
    let url = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("ak: dev webui: "))
        .with_context(|| format!("no `ak: dev webui: <url>` line on stderr: {text}"))?
        .trim();
    let rest = url
        .strip_prefix("http://")
        .with_context(|| format!("the console URL is plain http: {url}"))?;
    let (authority, query) = rest
        .split_once('/')
        .with_context(|| format!("the console URL carries a `?token=` query: {url}"))?;
    let token = query
        .strip_prefix("?token=")
        .with_context(|| format!("the console URL carries a `?token=` query: {url}"))?;
    let (host, port) = authority
        .rsplit_once(':')
        .with_context(|| format!("the console URL names a port: {url}"))?;
    let port: u16 = port
        .parse()
        .with_context(|| format!("the console port parses: {url}"))?;
    Ok((format!("http://{host}:{port}"), port, token.to_string()))
}

/// One console API call against a dev instance; returns status + body.
fn dev_http(
    base: &str,
    cookie: Option<&str>,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String)> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-s",
        "-m",
        "30",
        "-o",
        "-",
        "-w",
        "\n%{http_code}",
        "-X",
        method,
    ]);
    if let Some(cookie) = cookie {
        cmd.arg("-H").arg(format!("Cookie: ak_console={cookie}"));
    }
    if let Some(body) = body {
        cmd.args(["-H", "content-type: application/json", "-d", body]);
    }
    cmd.arg(format!("{base}{path}"));
    let out = cmd.output().context("curl the dev console")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (resp, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    Ok((code.trim().parse().unwrap_or(0), resp.to_string()))
}

/// Exchange a console token for a session cookie (`POST /api/auth` with the
/// `X-Auth-Token` header — the path a browser takes). Returns the status and
/// the `ak_console` session id when one was handed out.
fn dev_exchange(base: &str, token: &str) -> Result<(u16, Option<String>)> {
    let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new("curl")
        .args(["-s", "-D", "-", "-o", sink, "-m", "10", "-X", "POST", "-H"])
        .arg(format!("X-Auth-Token: {token}"))
        .arg(format!("{base}/api/auth"))
        .output()
        .context("curl the dev console auth endpoint")?;
    let headers = String::from_utf8_lossy(&out.stdout).to_string();
    let mut status = 0u16;
    let mut cookie = None;
    for line in headers.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("HTTP/") {
            status = rest
                .split_whitespace()
                .nth(1)
                .and_then(|code| code.parse().ok())
                .unwrap_or(0);
        }
        if trimmed.len() >= 11 && trimmed[..11].eq_ignore_ascii_case("set-cookie:") {
            let pair = trimmed[11..].split(';').next().unwrap_or("").trim();
            if let Some(id) = pair.strip_prefix("ak_console=") {
                cookie = Some(id.to_string());
            }
        }
    }
    Ok((status, cookie))
}

fn dev_overview(base: &str, cookie: &str) -> Result<serde_json::Value> {
    let (code, body) = dev_http(base, Some(cookie), "GET", "/api/overview", None)?;
    if code != 200 {
        bail!("GET /api/overview -> {code}: {body}");
    }
    serde_json::from_str(&body).with_context(|| format!("the overview parses: {body}"))
}

fn dev_program(overview: &serde_json::Value, name: &str) -> Result<serde_json::Value> {
    overview["programs"]
        .as_array()
        .and_then(|programs| {
            programs
                .iter()
                .find(|p| p["name"].as_str() == Some(name))
                .cloned()
        })
        .with_context(|| format!("program {name:?} in the projection: {overview}"))
}

/// Poll the projection until `program` reaches `want`; returns its entry.
fn dev_wait_state(
    base: &str,
    cookie: &str,
    program: &str,
    want: &str,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let overview = dev_overview(base, cookie)?;
        let entry = dev_program(&overview, program)?;
        if entry["state"].as_str() == Some(want) {
            return Ok(entry);
        }
        if Instant::now() > deadline {
            bail!("timed out waiting for {program} to be {want}: {entry}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Listening TCP sockets owned by `pid`, as `(local address hex, port)`.
/// Linux only — `/proc` is the one source that needs no extra dependency.
#[cfg(target_os = "linux")]
fn listening_sockets_of(pid: u32) -> Vec<(String, u16)> {
    use std::collections::HashSet;
    let mut inodes = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
        for entry in entries.flatten() {
            if let Ok(target) = std::fs::read_link(entry.path()) {
                let target = target.to_string_lossy().to_string();
                if let Some(inode) = target
                    .strip_prefix("socket:[")
                    .and_then(|rest| rest.strip_suffix(']'))
                {
                    inodes.insert(inode.to_string());
                }
            }
        }
    }
    let mut out = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(table) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 10 || fields[3] != "0A" || !inodes.contains(fields[9]) {
                continue;
            }
            let Some((addr, port_hex)) = fields[1].split_once(':') else {
                continue;
            };
            out.push((
                addr.to_string(),
                u16::from_str_radix(port_hex, 16).unwrap_or(0),
            ));
        }
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn listening_sockets_of(_pid: u32) -> Vec<(String, u16)> {
    Vec::new()
}

/// The frame type of one WS binary frame (`msg_type`, bit 7 = zlib flag).
fn ws_frame_type(frame: &[u8]) -> Option<u8> {
    frame.first().map(|first| first & 0x7f)
}

/// Decode one WS frame payload (MessagePack, zlib when the compressed bit is
/// set) into JSON. Best effort: needs `python3` + `msgpack`; `None` otherwise,
/// and the frame-type assertions stay authoritative.
fn ws_payload_json(frame: &[u8]) -> Option<serde_json::Value> {
    use std::io::Write;
    const SCRIPT: &str = r#"
import sys, zlib, json
try:
    import msgpack
except Exception:
    sys.exit(3)
data = sys.stdin.buffer.read()
body = data[1:]
if data[0] & 0x80:
    body = zlib.decompress(body)
sys.stdout.write(json.dumps(msgpack.unpackb(body, raw=False)))
"#;
    let mut child = Command::new("python3")
        .args(["-I", "-c", SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(frame).ok()?;
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

type DevWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The handshake error is boxed so the `Err` variant stays small (clippy's
/// `result_large_err`); the caller matches on the boxed `Error::Http`.
type WsHandshakeError = Box<tokio_tungstenite::tungstenite::Error>;

async fn dev_ws_connect(
    port: u16,
    cookie: Option<&str>,
) -> std::result::Result<DevWs, WsHandshakeError> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .map_err(Box::new)?;
    if let Some(cookie) = cookie {
        let value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!(
            "ak_console={cookie}"
        ))
        .expect("a session id is a valid header value");
        request.headers_mut().insert("cookie", value);
    }
    let (ws, _response) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(Box::new)?;
    Ok(ws)
}

/// Connect with a session, send one log subscribe action, and read every
/// binary frame for `window`. The first frame is the snapshot; log frames
/// carry the replayed tail and then live output.
async fn dev_ws_log_frames(
    port: u16,
    cookie: &str,
    program: &str,
    stream: &str,
    window: Duration,
    trigger: Option<Box<dyn FnOnce() + Send>>,
) -> Result<Vec<Vec<u8>>> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let mut ws = dev_ws_connect(port, Some(cookie))
        .await
        .context("ws connect with a session for log follow")?;
    let mut frames = Vec::new();
    let first = tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .context("the console sends a first frame")?;
    match first {
        Some(Ok(Message::Binary(data))) => frames.push(data.to_vec()),
        other => bail!("the first ws frame is binary: {other:?}"),
    }
    let action = serde_json::json!({
        "action": "subscribe", "program": program, "stream": stream
    });
    ws.send(Message::Binary(serde_json::to_vec(&action)?.into()))
        .await
        .context("send the subscribe action")?;
    // Optional side effect once the subscription is on the wire (a marker
    // file that releases a waiting program, so logs arrive after subscribe).
    if let Some(trigger) = trigger {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            trigger();
        });
    }
    let deadline = tokio::time::Instant::now() + window;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        match tokio::time::timeout(deadline - now, ws.next()).await {
            Ok(Some(Ok(Message::Binary(data)))) => frames.push(data.to_vec()),
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => bail!("ws log frame error: {e}"),
            Ok(None) => break,
            Err(_) => break,
        }
    }
    Ok(frames)
}

/// Decode one WS log frame (type 3, uncompressed): `(program, stream, text)`.
/// Small log frames are never compressed; anything else returns `None`.
fn ws_log_frame(frame: &[u8]) -> Option<(String, u8, String)> {
    let first = *frame.first()?;
    if first & 0x7f != 3 || first & 0x80 != 0 {
        return None;
    }
    let rest = &frame[1..];
    if rest.len() < 3 {
        return None;
    }
    let name_len = u16::from_be_bytes([rest[0], rest[1]]) as usize;
    let end = 2 + name_len;
    if rest.len() < end + 1 {
        return None;
    }
    let name = String::from_utf8_lossy(&rest[2..end]).into_owned();
    let stream = rest[end];
    let text = String::from_utf8_lossy(&rest[end + 1..]).into_owned();
    Some((name, stream, text))
}

/// Connect with a session, keep the first frame, then read for `window` while
/// `trigger` runs on a side thread. Returns every binary frame in order.
async fn dev_ws_collect(
    port: u16,
    cookie: &str,
    window: Duration,
    trigger: Option<Box<dyn FnOnce() + Send>>,
) -> Result<Vec<Vec<u8>>> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let mut ws = dev_ws_connect(port, Some(cookie))
        .await
        .context("ws connect with a session")?;
    let mut frames = Vec::new();
    let first = tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .context("the console sends a first frame")?;
    match first {
        Some(Ok(Message::Binary(data))) => frames.push(data.to_vec()),
        other => bail!("the first ws frame is binary: {other:?}"),
    }
    if let Some(trigger) = trigger {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            trigger();
        });
    }
    let deadline = tokio::time::Instant::now() + window;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        match tokio::time::timeout(deadline - now, ws.next()).await {
            Ok(Some(Ok(Message::Binary(data)))) => frames.push(data.to_vec()),
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => bail!("ws frame error: {e}"),
            Ok(None) => break,
            Err(_) => break,
        }
    }
    Ok(frames)
}

/// A fake `xdg-open` that records its argv instead of launching anything, so
/// "did `ak dev` try to open a browser?" is observable without a desktop.
fn write_launcher_shim(dir: &Path, marker: &Path, exit_code: i32) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("xdg-open");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit {exit_code}\n",
            marker.display()
        ),
    )?;
    chmod_exec(&path)?;
    Ok(())
}

/// Every path under `dir` (files and dirs), sorted — the zero-disk snapshot.
fn tree_of(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path.display().to_string());
        }
    }
    out.sort();
    out
}

/// add-dev-webui (task 8.2): the dev console end to end — bootstrap URL,
/// session exchange, projection, program control, a declared action, the dev
/// capability gate, WS frames, the two console flags, token rotation and zero
/// on-disk residue. Runs BEFORE the daemon boots: the dev console must work
/// with no daemon at all.
fn dev_console_pass(bin: &Path) -> Result<()> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-devconsole-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let home = root.join("home");
    let shim = root.join("shim");
    for dir in [&proj, &home, &shim] {
        std::fs::create_dir_all(dir).context("create the dev console workspace")?;
    }
    let result = dev_console_scenarios(bin, &root, &proj, &home, &shim);
    let _ = std::fs::remove_dir_all(&root);
    result
}

fn dev_console_scenarios(
    bin: &Path,
    root: &Path,
    proj: &Path,
    home: &Path,
    shim: &Path,
) -> Result<()> {
    if current_uid_e2e() == 0 {
        println!(
            "    skip: `ak dev` refuses an elevated session (the console scenarios need a normal user)"
        );
        return Ok(());
    }
    if !cfg!(unix) {
        println!(
            "    skip: the dev console e2e is unix-only (signals, /proc listeners, xdg-open shim)"
        );
        return Ok(());
    }

    let sleep = find_sleep()?;
    let sleep_s = sleep.to_string_lossy().replace('\\', "/");
    let decl = proj.join(DECLARATION_FILE);
    std::fs::write(
        &decl,
        format!(
            "[app]\nname = \"devshop\"\n\n\
             [program.web]\ncommand = \"{sleep_s}\"\nargs = [\"100000\"]\nstartsecs = 0.2\nrestart = \"no\"\n\n\
             [program.web.action.build]\ncommand = \"echo build-ok pid=${{program.web.pid}} \
             state=${{program.web.state}} daemon_pid=${{daemon.pid}} socket='[${{daemon.socket}}]' \
             log_dir='[${{daemon.log_dir}}]' app_dir='[${{daemon.app_dir}}]'\"\ntimeout = 20\n"
        ),
    )?;
    // The short-lived twin in the same directory (`-f` selects it).
    std::fs::write(
        proj.join("short.toml"),
        "[program.one]\ncommand = \"sh\"\nargs = [\"-c\", \"echo short-out; sleep 0.3; exit 7\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n",
    )?;
    // An explicit `-c`: only its `[app-default]` may reach the run, and none
    // of its daemon directories may ever be created.
    let cfg = root.join("daemon.toml");
    let cfg_dirs = [root.join("apps"), root.join("state"), root.join("logs")];
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\n\
             app_dir = \"{app_dir}\"\n\n[app-default]\nstartsecs = 0.2\n",
            socket = socket_toml_value(&root.join("ak.sock")),
            log_dir = cfg_dirs[2].to_string_lossy().replace('\\', "/"),
            state_dir = cfg_dirs[1].to_string_lossy().replace('\\', "/"),
            app_dir = cfg_dirs[0].to_string_lossy().replace('\\', "/"),
        ),
    )?;

    let marker = shim.join("opened.txt");
    write_launcher_shim(shim, &marker, 0)?;
    let env: Vec<(&str, String)> = vec![
        (
            "PATH",
            format!(
                "{}:{}",
                shim.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        ),
        // Force the graphical-session branch so `--no-open` is a real
        // assertion: a launcher WOULD have run.
        ("DISPLAY", ":0".to_string()),
        // Keep any default-path side effect inside the workspace.
        ("HOME", home.display().to_string()),
        (
            "XDG_STATE_HOME",
            home.join(".local/state").display().to_string(),
        ),
    ];
    let cfg_s = cfg.display().to_string();
    let proj_s = proj.display().to_string();
    let default_log_dir = Path::new("/tmp/appkeeper");
    let default_before = (default_log_dir.exists(), tree_of(default_log_dir));

    step(
        "DC1. `ak dev --no-open` prints the bootstrap URL; `/api/mode` and `/api/health` are credential-free, the rest needs a session",
    );
    let mut dev = spawn_dev(
        bin,
        proj,
        &["--config", &cfg_s, "dev", &proj_s, "--no-open"],
        &env,
        &root.join("dev1.out"),
        &root.join("dev1.err"),
    )?;
    let dev_pid = dev.id();
    let log = wait_file_contains(
        &root.join("dev1.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let (base, port, token) = parse_dev_console_url(&log)?;
    expect(
        base.starts_with("http://127.0.0.1:"),
        &format!("the console is loopback-only: {base}"),
    )?;
    expect(
        token.len() >= 32,
        &format!(
            "the bootstrap token is a real secret ({} chars)",
            token.len()
        ),
    )?;
    if cfg!(target_os = "linux") {
        let listeners = listening_sockets_of(dev_pid);
        expect(
            listeners.iter().any(|(_, p)| *p == port),
            &format!("the console listens inside the `ak dev` process: {listeners:?}"),
        )?;
        expect(
            listeners
                .iter()
                .all(|(addr, _)| addr == "0100007F" || addr == "00000000000000000000000001000000"),
            &format!("every listener is loopback, never a wildcard: {listeners:?}"),
        )?;
    }

    let (code, body) = dev_http(&base, None, "GET", "/api/mode", None)?;
    expect(
        code == 200,
        &format!("GET /api/mode without a session -> 200, got {code}: {body}"),
    )?;
    expect(
        serde_json::from_str::<serde_json::Value>(&body).ok()
            == Some(serde_json::json!({ "mode": "dev" })),
        &format!("/api/mode names the dev host: {body}"),
    )?;
    let (code, body) = dev_http(&base, None, "GET", "/api/health", None)?;
    expect(
        code == 200,
        &format!("GET /api/health without a session -> 200, got {code}: {body}"),
    )?;
    let (code, body) = dev_http(&base, None, "GET", "/api/overview", None)?;
    expect(
        code == 401,
        &format!("the projection needs a session, got {code}: {body}"),
    )?;
    let (code, cookie) = dev_exchange(&base, &token)?;
    expect(
        code == 200 && cookie.is_some(),
        &format!("the bootstrap token buys a session: {code}"),
    )?;
    let cookie = cookie.context("the exchange handed out an ak_console session")?;

    step(
        "DC2. `/api/overview` carries the dev projection: state/pid/actions/config_path, dev daemon values, empty metrics and pending",
    );
    let running = dev_wait_state(&base, &cookie, "web", "running", Duration::from_secs(20))?;
    let pid1 = running["pid"]
        .as_u64()
        .context("the running program has a pid")?;
    expect(
        pid1 > 0,
        &format!("the projection carries a live pid: {pid1}"),
    )?;
    let actions: Vec<String> = running["actions"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| a["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    expect(
        actions == ["build"],
        &format!("the declared action is projected: {actions:?}"),
    )?;
    let overview = dev_overview(&base, &cookie)?;
    let decl_canon = std::fs::canonicalize(&decl)?;
    let config_path = running["config_path"].as_str().unwrap_or_default();
    expect(
        std::fs::canonicalize(config_path).ok().as_deref() == Some(decl_canon.as_path()),
        &format!("config_path is the declaration file: {config_path:?}"),
    )?;
    let daemon = &overview["daemon"];
    expect(
        daemon["socket"] == "dev (in-process)",
        &format!(
            "the projection exposes no control endpoint: {}",
            daemon["socket"]
        ),
    )?;
    let config_source = daemon["config_source"].as_str().unwrap_or_default();
    expect(
        std::fs::canonicalize(config_source).ok().as_deref() == Some(decl_canon.as_path()),
        &format!("config_source is the declaration file: {config_source:?}"),
    )?;
    expect(
        daemon["apps"] == 1,
        &format!("apps counts this run's declaration: {}", daemon["apps"]),
    )?;
    expect(
        daemon["managed_by"].is_null(),
        &format!(
            "no service manager in the dev host: {}",
            daemon["managed_by"]
        ),
    )?;
    expect(
        daemon["system"]["cpu_percent"].is_null()
            && daemon["system"]["mem_used_bytes"] == 0
            && daemon["system"]["mem_total_bytes"] == 0,
        &format!(
            "host metrics stay empty, never forged: {}",
            daemon["system"]
        ),
    )?;
    expect(
        running["cpu_percent"].is_null() && running["mem_bytes"].is_null(),
        &format!("program metrics stay empty: {running}"),
    )?;
    let pending = &overview["pending"];
    expect(
        pending["programs"].as_array().is_some_and(Vec::is_empty)
            && pending["apps_added"].as_array().is_some_and(Vec::is_empty)
            && pending["apps_removed"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && pending["errors"].as_array().is_some_and(Vec::is_empty),
        &format!("pending is empty in the dev host: {pending}"),
    )?;

    step(
        "DC3. program control: start on running is 409, stop converges and is idempotent, start brings a new pid, and the run survives a stop",
    );
    let (code, body) = dev_http(
        &base,
        Some(&cookie),
        "POST",
        "/api/programs/web/start",
        None,
    )?;
    expect(
        code == 409,
        &format!("start on a running program is a conflict, got {code}: {body}"),
    )?;
    expect(
        dev_program(&dev_overview(&base, &cookie)?, "web")?["state"] == "running",
        "the refused start changed nothing",
    )?;
    let (code, body) = dev_http(&base, Some(&cookie), "POST", "/api/programs/web/stop", None)?;
    expect(code == 200, &format!("stop -> 200, got {code}: {body}"))?;
    expect(
        serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .is_some_and(|v| v.get("result").is_some()),
        &format!("the control response keeps the `{{\"result\": ...}}` shape: {body}"),
    )?;
    let stopped = dev_wait_state(&base, &cookie, "web", "stopped", Duration::from_secs(20))?;
    expect(
        stopped["pid"].is_null(),
        &format!("a stopped program has no pid: {stopped}"),
    )?;
    expect(dev.alive(), "the run keeps going after a console stop")?;
    std::thread::sleep(Duration::from_millis(800));
    let still = dev_program(&dev_overview(&base, &cookie)?, "web")?;
    expect(
        still["state"] == "stopped",
        &format!("a console stop is not revived by the restart policy: {still}"),
    )?;
    let (code, body) = dev_http(&base, Some(&cookie), "POST", "/api/programs/web/stop", None)?;
    expect(
        code == 200,
        &format!("stop is idempotent on a stopped program, got {code}: {body}"),
    )?;
    let (code, body) = dev_http(
        &base,
        Some(&cookie),
        "POST",
        "/api/programs/web/start",
        None,
    )?;
    expect(code == 200, &format!("start -> 200, got {code}: {body}"))?;
    let restarted = dev_wait_state(&base, &cookie, "web", "running", Duration::from_secs(20))?;
    let pid2 = restarted["pid"]
        .as_u64()
        .context("the restarted program has a pid")?;
    expect(
        pid2 != pid1,
        &format!("start brings a new pid ({pid1} -> {pid2})"),
    )?;

    step(
        "DC4. a declared action runs on the daemon path: ActionResult fields, `${daemon.pid}` is the dev pid, the other `${daemon.*}` are empty",
    );
    let (code, body) = dev_http(
        &base,
        Some(&cookie),
        "POST",
        "/api/programs/web/actions/build",
        None,
    )?;
    expect(
        code == 200,
        &format!("the action endpoint answers 200, got {code}: {body}"),
    )?;
    let result: serde_json::Value =
        serde_json::from_str(&body).with_context(|| format!("the action result parses: {body}"))?;
    expect(
        result["program"] == "web" && result["action"] == "build",
        &format!("program/action echo the call: {result}"),
    )?;
    expect(
        result["exit_code"] == 0,
        &format!("the action's exit code is reported: {result}"),
    )?;
    expect(
        result["timed_out"] == false,
        &format!("a fast action is not a timeout: {result}"),
    )?;
    expect(
        result["duration_ms"].is_u64(),
        &format!("duration_ms is a number: {result}"),
    )?;
    let output = result["output"].as_str().unwrap_or_default();
    expect(
        output.contains("build-ok"),
        &format!("the output tail rides the response: {output:?}"),
    )?;
    expect(
        output.contains(&format!("pid={pid2}")),
        &format!("`${{program.web.pid}}` is substituted before the shell: {output:?}"),
    )?;
    expect(
        output.contains("state=running"),
        &format!("`${{program.web.state}}` resolves: {output:?}"),
    )?;
    expect(
        output.contains(&format!("daemon_pid={dev_pid}")),
        &format!("`${{daemon.pid}}` is the `ak dev` pid: {output:?}"),
    )?;
    expect(
        output.contains("socket=[]")
            && output.contains("log_dir=[]")
            && output.contains("app_dir=[]"),
        &format!("dev has no control endpoint, log_dir or app_dir: {output:?}"),
    )?;

    step(
        "DC5. the dev capability gate: remove/apply/pending are 403, logs is 200 from the memory ring, and nothing changed",
    );
    for (method, path) in [
        ("POST", "/api/apps/devshop/remove"),
        ("POST", "/api/programs/web/remove"),
        ("POST", "/api/apply"),
        ("GET", "/api/pending"),
    ] {
        let (code, body) = dev_http(&base, Some(&cookie), method, path, None)?;
        expect(
            code == 403 && body.contains("dev 宿主不支持"),
            &format!("{method} {path} is refused by the dev host: {code} {body}"),
        )?;
    }
    let (code, body) = dev_http(&base, None, "POST", "/api/apply", None)?;
    expect(
        code == 403,
        &format!("the gate answers before the session guard too: {code} {body}"),
    )?;
    let (code, body) = dev_http(&base, None, "GET", "/api/programs/web/logs", None)?;
    expect(
        code == 401,
        &format!("the dev log endpoint still requires a session: {code} {body}"),
    )?;
    let (code, body) = dev_http(&base, Some(&cookie), "GET", "/api/programs/web/logs", None)?;
    expect(
        code == 200,
        &format!("the dev log endpoint serves the memory ring: {code} {body}"),
    )?;
    let log_doc: serde_json::Value =
        serde_json::from_str(&body).with_context(|| format!("the log tail parses: {body}"))?;
    expect(
        log_doc["program"] == "web" && log_doc["lines"].is_array(),
        &format!("the log endpoint keeps the daemon shape: {body}"),
    )?;
    let after_gate = dev_program(&dev_overview(&base, &cookie)?, "web")?;
    expect(
        after_gate["state"] == "running" && after_gate["pid"].as_u64() == Some(pid2),
        &format!("the refused calls changed nothing: {after_gate}"),
    )?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("build a tokio runtime for the ws client")?;

    step(
        "DC5b. dev logs tail then follow over /ws: the ring tail is replayed first, then new output arrives as log frames",
    );
    let log_proj = root.join("logproj");
    std::fs::create_dir_all(&log_proj).context("create the log scenario project")?;
    let trunc_marker = log_proj.join("trunc.go");
    let trunc_long = "你".repeat(10); // 30 bytes > the 24-byte budget
    std::fs::write(
        log_proj.join(DECLARATION_FILE),
        format!(
            "[program.emitter]\ncommand = \"sh\"\n\
             args = [\"-c\", \"echo log-first; sleep 3; echo log-second; sleep 100000\"]\n\
             startsecs = 0.0\nrestart = \"no\"\n\n\
             [program.trunc]\ncommand = \"sh\"\n\
             args = [\"-c\", 'while [ ! -f \"{m}\" ]; do sleep 0.05; done; echo old; \
             sleep 0.2; echo {long}; sleep 100000']\n\
             startsecs = 0.0\nrestart = \"no\"\n\
             log = {{ buffer_size = \"24\" }}\n",
            m = trunc_marker.display(),
            long = trunc_long,
        ),
    )?;
    let log_proj_s = log_proj.display().to_string();
    let mut log_dev = spawn_dev(
        bin,
        &log_proj,
        &["dev", &log_proj_s, "--no-open"],
        &env,
        &root.join("dev-log.out"),
        &root.join("dev-log.err"),
    )?;
    let log_err = wait_file_contains(
        &root.join("dev-log.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let (log_base, log_port, log_token) = parse_dev_console_url(&log_err)?;
    let (log_code, log_cookie) = dev_exchange(&log_base, &log_token)?;
    expect(
        log_code == 200 && log_cookie.is_some(),
        &format!("the log scenario gets a session: {log_code}"),
    )?;
    let log_cookie = log_cookie.context("the log scenario session cookie")?;
    dev_wait_state(
        &log_base,
        &log_cookie,
        "emitter",
        "running",
        Duration::from_secs(20),
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, body) = dev_http(
            &log_base,
            Some(&log_cookie),
            "GET",
            "/api/programs/emitter/logs?stream=out&tail=5",
            None,
        )?;
        if code == 200 && body.contains("log-first") {
            break;
        }
        expect(
            Instant::now() < deadline,
            &format!("the tail carries log-first: {code} {body}"),
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let log_frames = rt.block_on(dev_ws_log_frames(
        log_port,
        &log_cookie,
        "emitter",
        "out",
        Duration::from_secs(5),
        None,
    ))?;
    let mut log_text = String::new();
    for frame in &log_frames {
        if let Some((name, stream, text)) = ws_log_frame(frame)
            && name == "emitter"
            && stream == 0
        {
            log_text.push_str(&text);
        }
    }
    expect(
        log_text.contains("log-first"),
        &format!("the ring tail is replayed on subscribe: {log_text:?}"),
    )?;
    expect(
        log_text.contains("log-second"),
        &format!("new output is followed as log frames: {log_text:?}"),
    )?;
    expect(
        log_text.find("log-first") < log_text.find("log-second"),
        &format!("tail precedes the followed line: {log_text:?}"),
    )?;

    step(
        "DC5c. dev log follow under a 24-byte budget: the overlong UTF-8 line reaches WS follow and the tail as its 24-byte prefix while the terminal echo keeps the full line",
    );
    dev_wait_state(
        &log_base,
        &log_cookie,
        "trunc",
        "running",
        Duration::from_secs(20),
    )?;
    let trunc_marker_bg = trunc_marker.clone();
    let trigger: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = std::fs::write(&trunc_marker_bg, "go\n");
    });
    let trunc_frames = rt.block_on(dev_ws_log_frames(
        log_port,
        &log_cookie,
        "trunc",
        "out",
        Duration::from_secs(5),
        Some(trigger),
    ))?;
    let mut trunc_text = String::new();
    for frame in &trunc_frames {
        if let Some((name, stream, text)) = ws_log_frame(frame)
            && name == "trunc"
            && stream == 0
        {
            trunc_text.push_str(&text);
        }
    }
    let trunc_prefix = "你".repeat(8); // 24 bytes, the largest valid prefix <= budget
    expect(
        trunc_text.contains(&trunc_prefix),
        &format!("WS follow sees the 24-byte valid UTF-8 prefix: {trunc_text:?}"),
    )?;
    expect(
        !trunc_text.contains(&trunc_long),
        &format!("WS follow never sees the 30-byte original line: {trunc_text:?}"),
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, body) = dev_http(
            &log_base,
            Some(&log_cookie),
            "GET",
            "/api/programs/trunc/logs?stream=out&tail=5",
            None,
        )?;
        let lines = if code == 200 {
            serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|doc| {
                    doc["lines"].as_array().map(|a| {
                        a.iter()
                            .filter_map(|l| l.as_str().map(str::to_string))
                            .collect::<Vec<String>>()
                    })
                })
        } else {
            None
        };
        if lines.as_deref() == Some(std::slice::from_ref(&trunc_prefix)) {
            break;
        }
        expect(
            Instant::now() < deadline,
            &format!("the trunc tail never became the single 24-byte prefix: {code} {body}"),
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let echo = std::fs::read_to_string(root.join("dev-log.out")).unwrap_or_default();
    expect(
        echo.contains(&format!("[trunc] {trunc_long}")),
        &format!("the terminal echo keeps the full overlong line: {echo:?}"),
    )?;
    log_dev.sigterm()?;
    let log_exit = log_dev.wait_exit(Duration::from_secs(20))?;
    expect(
        log_exit == 130,
        &format!("the log scenario exits 130 on SIGTERM, got {log_exit}"),
    )?;

    step(
        "DC5d. `log.file = true` writes `{declaration dir}/.appkeeper/logs` and rotates `.1.gz`, while the webui log view reads the same ring",
    );
    let file_proj = root.join("fileproj");
    std::fs::create_dir_all(&file_proj).context("create the log.file scenario project")?;
    std::fs::write(
        file_proj.join(DECLARATION_FILE),
        "[program.loggy]\ncommand = \"sh\"\n\
         args = [\"-c\", \"echo first-line; i=0; while [ $i -lt 80 ]; do echo line-$i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done; sleep 100000\"]\n\
         startsecs = 0.0\nrestart = \"no\"\n\
         log = { file = true, max_size = \"1KB\", keep = 1 }\n",
    )?;
    let file_proj_s = file_proj.display().to_string();
    let mut file_dev = spawn_dev(
        bin,
        &file_proj,
        &["--config", &cfg_s, "dev", &file_proj_s, "--no-open"],
        &env,
        &root.join("dev-file.out"),
        &root.join("dev-file.err"),
    )?;
    let file_err = wait_file_contains(
        &root.join("dev-file.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let (file_base, _file_port, file_token) = parse_dev_console_url(&file_err)?;
    let (file_code, file_cookie) = dev_exchange(&file_base, &file_token)?;
    expect(
        file_code == 200 && file_cookie.is_some(),
        &format!("the log.file scenario gets a session: {file_code}"),
    )?;
    let file_cookie = file_cookie.context("the log.file scenario session cookie")?;
    dev_wait_state(
        &file_base,
        &file_cookie,
        "loggy",
        "running",
        Duration::from_secs(20),
    )?;
    let log_dir = file_proj.join(".appkeeper").join("logs");
    let current = log_dir.join("loggy.out.log");
    let archive = log_dir.join("loggy.out.log.1.gz");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if current.exists() && archive.exists() {
            break;
        }
        expect(
            Instant::now() < deadline,
            &format!(
                "project log + rotation appear under {} (dir: {:?})",
                log_dir.display(),
                std::fs::read_dir(&log_dir).map(|rd| rd
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>())
            ),
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    expect(
        !log_dir.join("loggy.out.log.2.gz").exists(),
        "keep = 1 bounds the project archives",
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, body) = dev_http(
            &file_base,
            Some(&file_cookie),
            "GET",
            "/api/programs/loggy/logs?stream=out&tail=5",
            None,
        )?;
        if code == 200 && body.contains("line-79-") {
            break;
        }
        expect(
            Instant::now() < deadline,
            &format!("the webui log view sees the ring content: {code} {body}"),
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let current_text = std::fs::read_to_string(&current)?;
    expect(
        current_text.contains("line-79-"),
        &format!("the current project log holds the newest lines: {current_text:?}"),
    )?;
    file_dev.sigterm()?;
    let file_exit = file_dev.wait_exit(Duration::from_secs(20))?;
    expect(
        file_exit == 130,
        &format!("the log.file scenario exits 130 on SIGTERM, got {file_exit}"),
    )?;

    step(
        "DC6. `/ws` needs a session, its first frame is a snapshot, a stop pushes STATUS, and an unsubscribed session gets no log frames",
    );
    match rt.block_on(dev_ws_connect(port, None)) {
        Ok(_) => bail!("the console accepted /ws without a session"),
        Err(boxed) => match *boxed {
            tokio_tungstenite::tungstenite::Error::Http(response) => {
                expect(
                    response.status().as_u16() == 401,
                    &format!("/ws without a session is 401, got {}", response.status()),
                )?;
            }
            other => bail!("unexpected /ws handshake error: {other}"),
        },
    }
    let stop_base = base.clone();
    let stop_cookie = cookie.clone();
    let trigger: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = dev_http(
            &stop_base,
            Some(&stop_cookie),
            "POST",
            "/api/programs/web/stop",
            None,
        );
    });
    let frames = rt.block_on(dev_ws_collect(
        port,
        &cookie,
        Duration::from_millis(2500),
        Some(trigger),
    ))?;
    let types: Vec<u8> = frames.iter().filter_map(|f| ws_frame_type(f)).collect();
    expect(
        types.first() == Some(&1),
        &format!("the first frame is a SNAPSHOT (type 1): {types:?}"),
    )?;
    expect(
        types.iter().skip(1).any(|t| *t == 2),
        &format!("the console stop pushed a STATUS frame: {types:?}"),
    )?;
    expect(
        !types.iter().any(|t| *t == 3 || *t == 6),
        &format!("the dev host pushes no log frames: {types:?}"),
    )?;
    match ws_payload_json(&frames[0]) {
        Some(doc) => expect(
            doc["programs"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|p| p["name"] == "web")),
            &format!("the snapshot carries the program: {doc}"),
        )?,
        None => println!(
            "    skip: python3 + msgpack unavailable — the snapshot payload was not decoded"
        ),
    }
    dev_wait_state(&base, &cookie, "web", "stopped", Duration::from_secs(10))?;

    step(
        "DC7. `--no-open` launched no browser; SIGTERM ends the run with 130 and the console stops listening",
    );
    dev.sigterm()?;
    let code = dev.wait_exit(Duration::from_secs(20))?;
    expect(
        code == 130,
        &format!("a signal shutdown exits 130, got {code}"),
    )?;
    std::thread::sleep(Duration::from_millis(300));
    let opened = std::fs::read_to_string(&marker).unwrap_or_default();
    expect(
        opened.is_empty(),
        &format!("`--no-open` launched no browser: {opened:?}"),
    )?;
    expect(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "the console port stopped listening with the run",
    )?;

    step(
        "DC8. a new run rotates the token: the previous one is refused with 401, the fresh one works",
    );
    let mut dev2 = spawn_dev(
        bin,
        proj,
        &["--config", &cfg_s, "dev", &proj_s, "--no-open"],
        &env,
        &root.join("dev2.out"),
        &root.join("dev2.err"),
    )?;
    let log2 = wait_file_contains(
        &root.join("dev2.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let (base2, _port2, token2) = parse_dev_console_url(&log2)?;
    expect(token2 != token, "each run generates its own token")?;
    let (code, stale) = dev_exchange(&base2, &token)?;
    expect(
        code == 401 && stale.is_none(),
        &format!("the previous run's token is refused: {code}"),
    )?;
    let (code, fresh) = dev_exchange(&base2, &token2)?;
    expect(
        code == 200 && fresh.is_some(),
        &format!("the fresh token buys a session: {code}"),
    )?;
    let (code, body) = dev_http(&base2, fresh.as_deref(), "GET", "/api/mode", None)?;
    expect(
        code == 200 && body.contains("\"dev\""),
        &format!("the second instance serves the dev console: {code} {body}"),
    )?;
    dev2.sigterm()?;
    let code2 = dev2.wait_exit(Duration::from_secs(20))?;
    expect(
        code2 == 130,
        &format!("the second run also exits 130, got {code2}"),
    )?;

    step(
        "DC9. `--no-webui` serves nothing: no URL, no listener, no browser — and the run is unchanged",
    );
    let mut dev3 = spawn_dev(
        bin,
        proj,
        &["--config", &cfg_s, "dev", &proj_s, "--no-webui"],
        &env,
        &root.join("dev3.out"),
        &root.join("dev3.err"),
    )?;
    let pid3 = dev3.id();
    let log3 = wait_file_contains(
        &root.join("dev3.err"),
        "[web] running",
        Duration::from_secs(20),
    )?;
    expect(
        !log3.contains("dev webui"),
        &format!("no console URL and no console warning: {log3}"),
    )?;
    if cfg!(target_os = "linux") {
        let listeners = listening_sockets_of(pid3);
        expect(
            listeners.is_empty(),
            &format!("`--no-webui` binds no port at all: {listeners:?}"),
        )?;
    }
    expect(
        std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .is_empty(),
        "`--no-webui` launches no browser either",
    )?;
    dev3.sigterm()?;
    let code3 = dev3.wait_exit(Duration::from_secs(20))?;
    expect(
        code3 == 130,
        &format!("the run is unchanged without the console, got {code3}"),
    )?;

    step(
        "DC10. the default flags launch the browser (shimmed); a failing launcher only warns and never changes the run",
    );
    let mut dev4 = spawn_dev(
        bin,
        proj,
        &["--config", &cfg_s, "dev", &proj_s],
        &env,
        &root.join("dev4.out"),
        &root.join("dev4.err"),
    )?;
    let log4 = wait_file_contains(
        &root.join("dev4.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let (base4, _port4, _token4) = parse_dev_console_url(&log4)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(&marker)
        .unwrap_or_default()
        .is_empty()
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let opened = std::fs::read_to_string(&marker).unwrap_or_default();
    expect(
        opened.contains(&base4),
        &format!("the launcher received the console URL: {opened:?}"),
    )?;
    dev4.sigterm()?;
    let code4 = dev4.wait_exit(Duration::from_secs(20))?;
    expect(
        code4 == 130,
        &format!("opening a browser never changes the exit code, got {code4}"),
    )?;

    let fail_marker = shim.join("opened-fail.txt");
    write_launcher_shim(shim, &fail_marker, 3)?;
    let mut dev5 = spawn_dev(
        bin,
        proj,
        &["--config", &cfg_s, "dev", &proj_s],
        &env,
        &root.join("dev5.out"),
        &root.join("dev5.err"),
    )?;
    wait_file_contains(
        &root.join("dev5.err"),
        "ak: dev webui: ",
        Duration::from_secs(20),
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(root.join("dev5.err"))
        .unwrap_or_default()
        .contains("could not open the console URL")
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let log5 = std::fs::read_to_string(root.join("dev5.err")).unwrap_or_default();
    expect(
        log5.contains("ak: warning: could not open the console URL"),
        &format!("a failing launcher only warns: {log5}"),
    )?;
    expect(
        parse_dev_console_url(&log5).is_ok(),
        "the URL is still printed next to the warning",
    )?;
    dev5.sigterm()?;
    let code5 = dev5.wait_exit(Duration::from_secs(20))?;
    expect(
        code5 == 130,
        &format!("a failed browser open never changes the exit code, got {code5}"),
    )?;

    step(
        "DC11. a short-lived program ends the run by itself: the console closes with it and the exit code matches `--no-webui`",
    );
    let run_short = |extra: &[&str]| -> Result<(Option<i32>, String, String)> {
        let mut cmd = Command::new(bin);
        cmd.current_dir(proj)
            .args(["--config", &cfg_s, "dev", &proj_s, "-f", "short.toml"])
            .args(extra)
            .stdin(Stdio::null());
        for (key, value) in &env {
            cmd.env(key, value);
        }
        let out = cmd.output().context("run the short-lived `ak dev`")?;
        Ok((
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };
    let (code6, stdout6, stderr6) = run_short(&["--no-open"])?;
    expect(
        code6 == Some(7),
        &format!("the child's exit 7 is passed through with the console on: {code6:?}"),
    )?;
    expect(
        stdout6.contains("short-out") && !stdout6.lines().any(|line| line.starts_with("[one] ")),
        &format!("single-program stdout stays unprefixed: {stdout6:?}"),
    )?;
    let (_base6, port6, _token6) = parse_dev_console_url(&stderr6)?;
    expect(
        std::net::TcpStream::connect(("127.0.0.1", port6)).is_err(),
        "the console stopped listening when the run ended by itself",
    )?;
    let (code7, _stdout7, stderr7) = run_short(&["--no-webui"])?;
    expect(
        code7 == Some(7),
        &format!("the same declaration without the console exits 7 too: {code7:?}"),
    )?;
    expect(
        !stderr7.contains("dev webui"),
        &format!("`--no-webui` prints no console URL: {stderr7}"),
    )?;

    step(
        "DC12. nothing was written: declaration dir, the `-c` app_dir/state_dir/log_dir, the default log_dir and HOME",
    );
    let mut names: Vec<String> = std::fs::read_dir(proj)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    expect(
        names == [DECLARATION_FILE, "short.toml"],
        &format!("zero artifacts beside the declarations: {names:?}"),
    )?;
    for dir in &cfg_dirs {
        expect(
            !dir.exists(),
            &format!(
                "`ak dev` created no {} — the daemon keys are not its business",
                dir.display()
            ),
        )?;
    }
    expect(
        !root.join("ak.sock").exists(),
        "no control endpoint was created",
    )?;
    let home_paths = tree_of(home);
    expect(
        !home_paths.iter().any(|p| p.contains("appkeeper")),
        &format!("nothing appkeeper-shaped under HOME: {home_paths:?}"),
    )?;
    expect(
        default_before == (default_log_dir.exists(), tree_of(default_log_dir)),
        &format!(
            "the default log_dir is untouched: {:?}",
            tree_of(default_log_dir)
        ),
    )?;

    step(
        "DC13. no graphical session: the URL stays, exactly one `ak: warning:` line explains the skipped browser, no launcher runs and the exit code is unchanged",
    );
    // A fresh marker: the launcher shim must stay untouched, so this run
    // proves the headless branch never even tries (DC10 already wrote to the
    // previous one). `env_remove` after the `DISPLAY=:0` above leaves the
    // child with no graphical session at all.
    let headless_marker = shim.join("opened-headless.txt");
    write_launcher_shim(shim, &headless_marker, 0)?;
    let mut dev6 = {
        let out = std::fs::File::create(root.join("dev6.out"))?;
        let err = std::fs::File::create(root.join("dev6.err"))?;
        let mut cmd = Command::new(bin);
        cmd.current_dir(proj)
            .args(["--config", &cfg_s, "dev", &proj_s])
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        for (key, value) in &env {
            cmd.env(key, value);
        }
        cmd.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        DevProc::new(cmd.spawn().context("spawn a headless `ak dev`")?)
    };
    // Waiting on the hint (printed after the URL) also proves the URL line is
    // there: `parse_dev_console_url` hard-fails without it.
    let log6 = wait_file_contains(
        &root.join("dev6.err"),
        "no graphical session",
        Duration::from_secs(20),
    )?;
    parse_dev_console_url(&log6)?;
    let lines: Vec<&str> = log6.lines().collect();
    let url_line = lines
        .iter()
        .position(|line| line.trim().starts_with("ak: dev webui: "))
        .context("the dev console URL line on stderr")?;
    let hint = lines.get(url_line + 1).copied().unwrap_or_default();
    expect(
        hint.starts_with("ak: warning: ") && hint.contains("no graphical session"),
        &format!("the headless hint is the line right after the URL: {log6:?}"),
    )?;
    expect(
        lines
            .iter()
            .filter(|line| line.contains("no graphical session"))
            .count()
            == 1,
        &format!("exactly one headless hint line, never one per attempt: {log6:?}"),
    )?;
    // Give a (wrongly) spawned launcher thread time to record its invocation.
    std::thread::sleep(Duration::from_millis(500));
    expect(
        std::fs::read_to_string(&headless_marker)
            .unwrap_or_default()
            .is_empty(),
        "a headless session never invokes the browser launcher",
    )?;
    dev6.sigterm()?;
    let code8 = dev6.wait_exit(Duration::from_secs(20))?;
    expect(
        code8 == 130,
        &format!("the headless run still exits 130, got {code8}"),
    )?;
    Ok(())
}

// -- byte-budget log buffer scenario group (byte-budget-log-buffer) ----------

/// An isolated workspace with its own daemon, config, apps and log dir. The
/// daemon sets a non-default global budget (4MB) so a program that declares
/// no `log.buffer_size` proves the global key reaches the live ring.
fn setup_byte_budget_workspace() -> Result<Workspace> {
    let root = std::env::temp_dir().join(format!("ak-xtask-e2e-bytebudget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["apps", "logs", "state", "app-pass"] {
        std::fs::create_dir_all(root.join(d)).context("create byte-budget workspace dirs")?;
    }
    let control_socket = control_socket_in(&root);
    let log_dir = root.join("logs").to_string_lossy().replace('\\', "/");
    let state_dir = root.join("state").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("daemon.toml"),
        format!(
            "[daemon]\nsocket = {socket}\nlog_dir = \"{log_dir}\"\nstate_dir = \"{state_dir}\"\n\
             log_level = \"warn\"\nmonitor_interval = 0.3\napp_dir = \"apps\"\n\
             log_buffer_size = \"4MB\"\n",
            socket = socket_toml_value(&control_socket),
        ),
    )?;
    Ok(Workspace {
        root,
        control_socket,
        webui_port: 0,
    })
}

/// The four programs of the byte-budget scenario: `tiny` interleaves 20-byte
/// out/err lines under a 60-byte shared budget, `long` emits one overlong
/// multibyte UTF-8 line under 64 bytes, `emitter` waits for a marker before
/// emitting its 100-byte line (so follow can subscribe first), and `inherit`
/// declares no budget at all.
fn write_byte_budget_app(ws: &Workspace) -> Result<()> {
    let pad = |tag: &str| format!("{tag}{}", "x".repeat(20 - tag.len()));
    let tiny_script = format!(
        "echo {e0} >&2; sleep 0.4; echo {o1}; sleep 0.4; echo {o2}; sleep 0.4; \
         echo {o3}; sleep 0.4; echo {e9} >&2; sleep 30",
        e0 = pad("e0"),
        o1 = pad("o1"),
        o2 = pad("o2"),
        o3 = pad("o3"),
        e9 = pad("e9"),
    );
    let long_text = "你".repeat(30);
    let long_script = format!("echo old-line; sleep 0.2; echo {long_text}; sleep 30");
    let go_marker = ws.root.join("emitter.go");
    let emitter_script = format!(
        "while [ ! -f \"{go}\" ]; do sleep 0.05; done; echo before; sleep 0.2; \
         i=0; while [ $i -lt 100 ]; do printf A; i=$((i+1)); done; echo; sleep 30",
        go = go_marker.display(),
    );
    let decl = ws.root.join("app-pass").join(DECLARATION_FILE);
    std::fs::write(
        &decl,
        format!(
            r#"[app]

[program.tiny]
command = "sh"
args = ["-c", '{tiny_script}']
startsecs = 0.0
restart = "always"
log = {{ buffer_size = "60" }}

[program.long]
command = "sh"
args = ["-c", '{long_script}']
startsecs = 0.0
restart = "always"
log = {{ buffer_size = "64" }}

[program.emitter]
command = "sh"
args = ["-c", '{emitter_script}']
startsecs = 0.0
restart = "always"
log = {{ buffer_size = "32" }}

[program.inherit]
command = "sh"
args = ["-c", 'echo inherited; sleep 30']
startsecs = 0.0
restart = "always"
"#
        ),
    )?;
    link_registration(&decl, &ws.root.join("apps").join("bytes.toml"))?;
    Ok(())
}

/// The byte-budget scenario group: its own daemon this pass spawns and shuts
/// down itself.
fn byte_budget_pass(bin: &Path) -> Result<()> {
    if !cfg!(unix) {
        println!("    (windows: the byte-budget log scenario needs sh; skipping)");
        return Ok(());
    }
    let ws = setup_byte_budget_workspace()?;
    write_byte_budget_app(&ws)?;
    let mut daemon = spawn_daemon(bin, &ws)?;
    let result = byte_budget_scenarios(bin, &ws);
    shutdown_daemon(&ws, &mut daemon);
    let _ = std::fs::remove_dir_all(&ws.root);
    result
}

/// One program's projection entry from a status/programs document.
fn projected_program<'a>(doc: &'a serde_json::Value, name: &str) -> Result<&'a serde_json::Value> {
    doc["programs"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"].as_str() == Some(name)))
        .with_context(|| format!("program {name:?} in the projection: {doc}"))
}

/// The in-memory tail of one stream via the control-plane log endpoint.
fn log_tail(ws: &Workspace, program: &str, stream: &str) -> Result<Vec<String>> {
    let body = api(
        ws,
        &format!("/v1/programs/{program}/logs?stream={stream}&tail=500"),
    )?;
    let doc: serde_json::Value = serde_json::from_str(&body)?;
    Ok(doc["lines"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

/// Poll until the in-memory tail of `program`/`stream` equals `want` exactly.
fn wait_log_tail(ws: &Workspace, program: &str, stream: &str, want: &[String]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let lines = log_tail(ws, program, stream)?;
        if lines == want {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("program[{program}] {stream} tail never became {want:?}; got {lines:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn byte_budget_scenarios(bin: &Path, ws: &Workspace) -> Result<()> {
    let pad = |tag: &str| format!("{tag}{}", "x".repeat(20 - tag.len()));
    let (e0, o1, o2, o3, e9) = (pad("e0"), pad("o1"), pad("o2"), pad("o3"), pad("e9"));

    for name in ["tiny", "long", "emitter", "inherit"] {
        wait_running(ws, name)?;
    }

    step(
        "BB1. daemon.log_buffer_size (4MB) and per-program log.buffer_size project on /v1/status and /v1/programs",
    );
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    let listed: serde_json::Value = serde_json::from_str(&api(ws, "/v1/programs")?)?;
    expect(
        status["daemon"]["log_buffer_bytes"].as_u64() == Some(4 * 1024 * 1024),
        &format!(
            "daemon.log_buffer_bytes is the parsed daemon global (4MB): {}",
            status["daemon"]
        ),
    )?;
    expect(
        status["daemon"].get("log_buffer_lines").is_none(),
        "the removed daemon.log_buffer_lines is not projected",
    )?;
    for (name, bytes) in [
        ("tiny", 60u64),
        ("long", 64),
        ("emitter", 32),
        ("inherit", 4 * 1024 * 1024),
    ] {
        for (surface, doc) in [("/v1/status", &status), ("/v1/programs", &listed)] {
            let p = projected_program(doc, name)?;
            expect(
                p["log_buffer_bytes"].as_u64() == Some(bytes),
                &format!("{surface} program {name} projects log_buffer_bytes {bytes}: {p}"),
            )?;
            expect(
                p.get("log_buffer_lines").is_none(),
                &format!("{surface} program {name} carries no legacy log_buffer_lines: {p}"),
            )?;
        }
    }

    step(
        "BB2. out+err share one 60-byte budget: oldest whole lines are evicted across streams, disk keeps every line",
    );
    // Arrival order (0.4s apart): e0(err) -> o1(out) -> o2(out) -> o3(out) ->
    // e9(err). The shared budget is 60 bytes of 20-byte lines, so the final
    // entries are o2, o3, e9: e0 was evicted by the out lines and o1 by the
    // later err line, proving the eviction queue spans both streams.
    wait_log_tail(ws, "tiny", "out", &[o2.clone(), o3.clone()])?;
    wait_log_tail(ws, "tiny", "err", &[e9.clone()])?;
    let out_lines = log_tail(ws, "tiny", "out")?;
    let err_lines = log_tail(ws, "tiny", "err")?;
    let retained: usize = out_lines
        .iter()
        .chain(err_lines.iter())
        .map(String::len)
        .sum();
    expect(
        retained == 60,
        &format!(
            "the shared buffer retains 60 bytes across both streams, got {retained}: out={out_lines:?} err={err_lines:?}"
        ),
    )?;
    let disk_out = wait_file_contains(
        &ws.root.join("logs/tiny.out.log"),
        &o3,
        Duration::from_secs(10),
    )?;
    let disk_err = wait_file_contains(
        &ws.root.join("logs/tiny.err.log"),
        &e9,
        Duration::from_secs(10),
    )?;
    for (line, where_) in [
        (&o1, &disk_out),
        (&o2, &disk_out),
        (&o3, &disk_out),
        (&e0, &disk_err),
        (&e9, &disk_err),
    ] {
        expect(
            where_.contains(line.as_str()),
            &format!("the on-disk log keeps the full line {line:?}"),
        )?;
    }
    expect(
        !out_lines.iter().any(|l| l == &o1) && !err_lines.iter().any(|l| l == &e0),
        "the evicted whole lines are gone from the memory buffer",
    )?;

    step(
        "BB3. a line over budget keeps only its valid UTF-8 prefix in memory while the disk file keeps the original",
    );
    let long_text = "你".repeat(30); // 90 bytes > 64
    let prefix = "你".repeat(21); // 63 bytes, the largest valid prefix <= 64
    wait_log_tail(ws, "long", "out", &[prefix.clone()])?;
    let disk_long = wait_file_contains(
        &ws.root.join("logs/long.out.log"),
        &long_text,
        Duration::from_secs(10),
    )?;
    expect(
        disk_long.contains("old-line"),
        "the disk file keeps the earlier line the oversize line evicted in memory",
    )?;
    expect(
        prefix.len() == 63,
        &format!(
            "the retained prefix is 63 bytes (a char boundary), got {}",
            prefix.len()
        ),
    )?;

    step(
        "BB4. `ak log -f` follows the truncated line; the ring drops the earlier line while the disk file keeps the complete original",
    );
    let prefix_a = "A".repeat(32);
    let full_a = "A".repeat(100);
    let follow_path = ws.root.join("emitter.follow.out");
    let follow_file = std::fs::File::create(&follow_path)?;
    let mut follow = Command::new(bin)
        .arg("--config")
        .arg(ws.root.join("daemon.toml"))
        .args(["log", "emitter", "--tail", "1", "-f"])
        .stdout(Stdio::from(follow_file))
        .stderr(Stdio::null())
        .spawn()
        .context("spawn `ak log -f` for the byte-budget program")?;
    let follow_result = (|| -> Result<()> {
        // Let the follower connect (the program waits for its trigger file).
        std::thread::sleep(Duration::from_millis(700));
        expect(
            matches!(follow.try_wait(), Ok(None)),
            "`ak log -f` is still following before the trigger",
        )?;
        std::fs::write(ws.root.join("emitter.go"), "go\n")?;
        let text = wait_file_contains(&follow_path, &prefix_a, Duration::from_secs(10))?;
        expect(
            !text.contains(&full_a),
            &format!(
                "follow receives the 32-byte prefix, never the original 100-byte line: {text:?}"
            ),
        )?;
        wait_log_tail(ws, "emitter", "out", &[prefix_a.clone()])?;
        let disk = wait_file_contains(
            &ws.root.join("logs/emitter.out.log"),
            &full_a,
            Duration::from_secs(10),
        )?;
        expect(
            disk.contains("before"),
            "the disk file keeps the earlier line evicted from the ring",
        )?;
        Ok(())
    })();
    let _ = follow.kill();
    let _ = follow.wait();
    follow_result?;

    step(
        "BB5. an apply that reloads a new daemon global does not retrofit existing programs, while a program it creates takes the new global",
    );
    // A reload/apply changes `daemon.log_buffer_size` (4MB -> 8MB) and adds a
    // program in the same batch. Existing programs keep their
    // construction-time ring (4MB); the newly created program must inherit the
    // freshly loaded global (8MB) — the budget each program's projection
    // advertises.
    let decl = ws.root.join("app-pass").join(DECLARATION_FILE);
    let existing = std::fs::read_to_string(&decl)?;
    std::fs::write(
        &decl,
        format!(
            "{existing}\n[program.fresh]\ncommand = \"sleep 30\"\nstartsecs = 0.0\nrestart = \"no\"\n"
        ),
    )?;
    let cfg_path = ws.root.join("daemon.toml");
    let cfg_text = std::fs::read_to_string(&cfg_path)?;
    std::fs::write(
        &cfg_path,
        cfg_text.replace("log_buffer_size = \"4MB\"", "log_buffer_size = \"8MB\""),
    )?;
    cli(bin, ws, &["apply"])?;
    let status: serde_json::Value = serde_json::from_str(&api(ws, "/v1/status")?)?;
    expect(
        status["daemon"]["log_buffer_bytes"].as_u64() == Some(8 * 1024 * 1024),
        &format!(
            "the apply published the new daemon global (8MB): {}",
            status["daemon"]
        ),
    )?;
    let inherit = projected_program(&status, "inherit")?;
    expect(
        inherit["log_buffer_bytes"].as_u64() == Some(4 * 1024 * 1024),
        &format!("an existing program keeps its construction-time budget: {inherit}"),
    )?;
    let fresh = projected_program(&status, "fresh")?;
    expect(
        fresh["log_buffer_bytes"].as_u64() == Some(8 * 1024 * 1024),
        &format!("a program created by the applying reload takes the new global budget: {fresh}"),
    )?;
    Ok(())
}

/// Linux-only scan for Chromium processes started by Playwright's test
/// harness: Playwright's bundled browser lives under `ms-playwright` and its
/// temporary profile is named `playwright_chromiumdev_profile-*`. A user's
/// real desktop browser (e.g. system Chrome launched by a desktop session)
/// does not match either marker and is never touched.
#[cfg(target_os = "linux")]
fn leftover_test_browser_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        let mut matched = false;
        if let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) {
            let text = String::from_utf8_lossy(&cmdline);
            if text.contains("playwright_chromiumdev_profile") {
                matched = true;
            }
        }
        if !matched && let Ok(exe) = std::fs::read_link(entry.path().join("exe")) {
            let text = exe.to_string_lossy();
            if text.contains("ms-playwright")
                || text.contains("chromium_headless_shell")
                || text.contains("chrome-headless-shell")
            {
                matched = true;
            }
        }
        if matched {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// e2e teardown: wait briefly for Playwright's finally-close to finish, then
/// terminate any leftover bundled test browser and fail if something refuses
/// to die. No test run may leave a Chromium process behind for the operator
/// to clean up manually.
fn cleanup_test_browsers() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let grace = Instant::now() + Duration::from_secs(1);
        while !leftover_test_browser_pids().is_empty() && Instant::now() < grace {
            std::thread::sleep(Duration::from_millis(50));
        }
        let leftovers = leftover_test_browser_pids();
        if leftovers.is_empty() {
            println!("    ok: no Playwright/Chromium test browser process remains");
            return Ok(());
        }
        for pid in &leftovers {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !leftover_test_browser_pids().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let stubborn = leftover_test_browser_pids();
        for pid in &stubborn {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !leftover_test_browser_pids().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let after = leftover_test_browser_pids();
        if !after.is_empty() {
            bail!("test browser process(es) survived cleanup: {after:?}");
        }
        println!(
            "    ok: terminated {} leftover test browser process(es)",
            leftovers.len()
        );
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = Instant::now();
        println!(
            "    skip: test browser process cleanup is linux-only (Playwright closes in finally)"
        );
        Ok(())
    }
}

pub(crate) fn run(args: Args) -> Result<()> {
    let started = Instant::now();
    // The e2e drives the MANUAL-start path end to end. A harness that itself
    // runs inside a systemd scope (a desktop user session, a CI runner unit)
    // leaks INVOCATION_ID into every child — CLI auto-pulled daemons included
    // — which would flip managed_by to `systemd` and turn the managed-shutdown
    // refusals on for every scenario. The gated SM smoke is unaffected: a real
    // systemd manager re-injects the variable into the unit's own environment.
    // SAFETY: single-threaded at entry — no other thread reads the environment
    // yet, and every later child inherits the cleaned table.
    unsafe { std::env::remove_var("INVOCATION_ID") };
    let bin = crate::build_daemon()?;
    let ws = setup_workspace("main")?;
    // The actions scenario app must exist before the daemon boots (bootstrap
    // loads it, restart = "no" keeps everything under our control).
    setup_actions_app(&ws, &bin)?;

    println!(
        "workspace: {}\ndaemon: run (webui 127.0.0.1:{} via [webui]), control endpoint {}",
        ws.root.display(),
        ws.webui_port,
        ws.control_socket.display()
    );
    // Offline scenarios first: the daemon must NOT be running yet.
    offline_pass(&bin, &ws)?;
    actions_offline_pass(&bin, &ws)?;
    config_pass(&bin, &ws)?;
    // add-foreground-run: its own project, and deliberately BEFORE the daemon
    // boots — `ak dev` must work with no daemon at all.
    foreground_dev_pass(&bin)?;
    // add-dev-webui: the embedded console of `ak dev`, also before the daemon
    // exists (the console must never borrow the control plane).
    dev_console_pass(&bin)?;
    // byte-budget-log-buffer: its own isolated daemon proves the shared
    // out+err byte budget, projections, truncation and follow end to end.
    byte_budget_pass(&bin)?;
    let mut daemon = spawn_daemon(&bin, &ws)?;
    let result = (|| {
        cli_pass(&bin, &ws)?;
        actions_online_pass(&bin, &ws)?;
        revamp_pass(&bin)?;
        remove_guard_pass(&bin)?;
        run_daemon_first_pass(&bin)?;
        standalone_pass(&bin)?;
        compose_up_pass(&bin)?;
        detach_pass(&bin)?;
        boot_sim_pass(&bin)?;
        state_dir_pass(&bin)?;
        stop_signal_pass(&bin)?;
        webui_pass(&bin, &ws)?;
        identity_pass(&bin)?;
        sandbox_pass(&bin)?;
        if args.no_browser {
            println!("\n(--no-browser: skipping browser pass)");
            println!("(--no-browser: skipping bench webui pass)");
        } else {
            browser_pass(&bin, &ws)?;
            browser_layout_pass(&bin, &ws)?;
            browser_log_pass(&bin, &ws)?;
            browser_density_pass(&bin, &ws)?;
            browser_metrics_pass(&bin, &ws)?;
            bench_webui_pass(&bin, &ws)?;
        }
        bench_pass(&bin, &ws)?;
        tcp_control_endpoint_pass(&bin)?;
        systemd_smoke_pass(&bin)?;
        #[cfg(windows)]
        windows_service_pass(&bin)?;
        Ok(())
    })();

    step("BC. test browser cleanup: no Playwright/Chromium process is left behind");
    let browser_cleanup = cleanup_test_browsers();
    shutdown_daemon(&ws, &mut daemon);
    let outcome = match (result, browser_cleanup) {
        (Ok(()), Ok(())) => {
            println!(
                "\nACCEPTANCE E2E PASSED ({:.1}s)",
                started.elapsed().as_secs_f64()
            );
            Ok(())
        }
        (Ok(()), Err(e)) => {
            eprintln!("\nACCEPTANCE E2E FAILED: {e:#}");
            Err(e)
        }
        (Err(e), _) => {
            eprintln!("\nACCEPTANCE E2E FAILED: {e:#}");
            Err(e)
        }
    };
    if args.keep {
        println!("workspace kept at {}", ws.root.display());
    } else if let Err(e) = std::fs::remove_dir_all(&ws.root) {
        eprintln!("warning: cleanup failed: {e}");
    }
    outcome
}
