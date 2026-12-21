//! appkeeper — a cross-platform, application-layer process keeper with a TOML
//! layered config (global daemon config + per-app deployment files).
//!
//! `ak daemon start` is the daemon entry (the only one); everything else is a
//! client: `start`/`stop`/`restart` control registered apps (control-plane
//! actions over the HTTP/1.1 API carried on a local IPC endpoint), `run`
//! registers and starts an ad-hoc command line, `ps` is the runtime overview,
//! and compose/remove manage the app registry (app_dir links).

mod action;
mod api;
mod assets;
mod client;
mod config;
mod daemonize;
mod foreground;
mod health;
mod metrics;
mod platform;
mod program;
mod pump;
mod registry;
#[cfg(target_os = "linux")]
mod sandbox;
mod server;
mod service;
mod shell;
mod shutdown_signal;
mod supervisor;
mod target;
mod transport;
mod web;
mod webui_open;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use log::info;

use crate::config::DaemonConfig;
use crate::registry::AddOptions;
use crate::supervisor::{Host, Supervisor};
use crate::target::Target;

const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_CONFIG: i32 = 2;
/// Client contract: 3 = daemon unreachable (mapped by `client::exit_code_of`).
const EXIT_UNREACHABLE: i32 = 3;

/// The fixed human hint for a `--force` run whose rendered config is
/// byte-identical to the record on disk: nothing was done, exit 0
/// (refuse-run-existing-app D6).
const UNCHANGED_HINT: &str = "配置无修改，不做任何动作";

#[derive(Parser, Debug)]
#[command(
    name = "ak",
    version,
    about = "Cross-platform application-layer process keeper (daemon + CLI)",
    after_help = "Examples:
  ak daemon start                 # start the daemon
  ak dev                          # run this dir's declaration in this terminal (no daemon)
  ak compose up                   # register + start the declaration via the daemon
  ak run -- npx serve             # register standalone program npx
  ak start npx                    # one program (app-internal: <app>/<program>)
  ak stop gateway/all             # whole app"
)]
struct Cli {
    /// Path to the daemon config file (default: platform location)
    #[arg(short = 'c', long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Run or manage the daemon (start / install / uninstall / shutdown)
    Daemon {
        #[command(subcommand)]
        cmd: Option<DaemonCmd>,
    },
    /// Start a program or a whole app (all its programs, in order)
    Start {
        /// Target: `<program>`, `<app>/<program>`, or a whole app `<app>/all`
        /// (a single token is a program name; `all` alone is reserved)
        #[arg(value_name = "TARGET")]
        app: String,
        /// Legacy two-positional form: `<app> <program>`
        #[arg(value_name = "PROGRAM")]
        program: Option<String>,
        /// Machine-readable JSON output
        #[arg(long = "json")]
        json: bool,
    },
    /// Register and start a new command line as a standalone program (daemon
    /// required). The record lives in `app_dir/adhoc/` and is addressed by its
    /// program name; `--name` is optional (the command stem is used, and an
    /// occupied name advances to `<stem>-N`). A same-name record is refused
    /// with 409; `--force` overwrites a tool-generated `adhoc/` record
    /// (identical config is a no-op)
    Run {
        /// The command line: everything after `--`
        #[arg(
            last = true,
            num_args = 1..,
            allow_hyphen_values = true,
            value_name = "CMD",
            conflicts_with = "cmd_str"
        )]
        cmd: Vec<String>,
        /// The command line as one shell-like string
        #[arg(long = "cmd", value_name = "COMMAND")]
        cmd_str: Option<String>,
        /// Program name (default: the command stem, deduplicated as
        /// `<stem>-N`; a single name — `/` is not allowed)
        #[arg(long = "name", value_name = "PROGRAM")]
        name: Option<String>,
        /// Human-facing description of the standalone program
        #[arg(long = "desc")]
        desc: Option<String>,
        /// Ad-hoc restart policy: no | on-failure | always | unless-stopped
        #[arg(long = "restart", value_parser = ["no", "on-failure", "always", "unless-stopped"])]
        restart: Option<String>,
        /// Ad-hoc first restart delay in seconds
        #[arg(long = "restart-backoff")]
        restart_backoff: Option<f64>,
        /// Ad-hoc environment variable K=V (repeatable)
        #[arg(long = "env")]
        envs: Vec<String>,
        /// Ad-hoc working directory (default: current directory)
        #[arg(long = "workdir")]
        workdir: Option<PathBuf>,
        /// Overwrite an existing tool-generated `adhoc/` record (default:
        /// refuse a same-name record with 409)
        #[arg(long = "force")]
        force: bool,
        /// Machine-readable JSON output
        #[arg(long = "json")]
        json: bool,
    },
    /// Validate the daemon config and all registered apps
    Validate {
        /// Validate only this app config file
        path: Option<PathBuf>,
    },
    /// Manage the daemon config file (--init/--set/--get/--delete/--edit/--reload)
    Config {
        /// Set a daemon config key (repeatable): --set log_level=debug
        #[arg(long = "set", value_name = "KEY=VALUE", conflicts_with_all = ["get", "delete", "edit", "init"])]
        set: Vec<String>,
        /// Print a key's effective value (repeatable)
        #[arg(long = "get", value_name = "KEY", conflicts_with_all = ["delete", "edit", "init", "reload"])]
        get: Vec<String>,
        /// Remove a key or whole section (repeatable), e.g. --delete webui
        #[arg(long = "delete", value_name = "KEY", conflicts_with_all = ["edit", "init"])]
        delete: Vec<String>,
        /// Edit the config in $VISUAL/$EDITOR, then validate it
        #[arg(long = "edit", conflicts_with = "init")]
        edit: bool,
        /// Create a fresh config, app dir and example template
        #[arg(long = "init", conflicts_with = "reload")]
        init: bool,
        /// Ask the daemon to re-read the config and rescan (daemon required)
        #[arg(long = "reload")]
        reload: bool,
    },
    /// Show programs and their state
    Ps {
        /// Include registered apps that are not running (offline: local list)
        #[arg(long = "all")]
        all: bool,
        /// Output format: table (default) or json
        #[arg(long = "out", value_parser = ["json", "table"], default_value = "table")]
        out: String,
    },
    /// Stop a program or a whole app (all its programs, in reverse order)
    Stop {
        /// Target: `<program>`, `<app>/<program>`, or a whole app `<app>/all`
        /// (a single token is a program name; `all` alone is reserved)
        #[arg(value_name = "TARGET")]
        app: String,
        /// Legacy two-positional form: `<app> <program>`
        #[arg(value_name = "PROGRAM")]
        program: Option<String>,
    },
    /// Restart a program or a whole app (all its programs)
    Restart {
        /// Target: `<program>`, `<app>/<program>`, or a whole app `<app>/all`
        /// (a single token is a program name; `all` alone is reserved)
        #[arg(value_name = "TARGET")]
        app: String,
        /// Legacy two-positional form: `<app> <program>`
        #[arg(value_name = "PROGRAM")]
        program: Option<String>,
    },
    /// Run a custom action of one program (exit code passed through)
    Action {
        /// Program name (a single-program app's program has the app's name)
        #[arg(value_name = "PROGRAM")]
        program: String,
        /// Action name
        #[arg(value_name = "ACTION")]
        name: String,
    },
    /// Send a whitelist signal to one program (unix only)
    Signal {
        /// Program name (a single-program app's program has the app's name)
        #[arg(value_name = "PROGRAM")]
        program: String,
        /// Signal: TERM | INT | HUP | QUIT | USR1 | USR2
        #[arg(value_name = "SIGNAL")]
        signal: String,
    },
    /// Print a program's PID
    Pid {
        /// Program name (a single-program app's program has the app's name)
        #[arg(value_name = "PROGRAM")]
        name: String,
    },
    /// Show or follow program logs
    Log {
        /// One or more program names
        #[arg(required = true, value_name = "PROGRAM")]
        names: Vec<String>,
        /// Lines to show (default 20)
        #[arg(long = "tail", default_value = "20")]
        tail: usize,
        /// Follow new output
        #[arg(short = 'f', long = "follow")]
        follow: bool,
        /// Which stream: out (default), err, or both
        #[arg(long = "stream", value_parser = ["out", "err", "both"], default_value = "out")]
        stream: String,
    },
    /// Apply pending config changes (all, or one target)
    Apply {
        /// Target: `<program>`, `<app>/<program>`, or `<app>/all`
        /// (default: all pending; a single token is a program name)
        #[arg(default_value = None, value_name = "TARGET")]
        app: Option<String>,
        /// Legacy two-positional form: `<app> <program>`
        #[arg(default_value = None, value_name = "PROGRAM")]
        program: Option<String>,
        /// Also restart unchanged programs (user-stopped ones stay stopped)
        #[arg(long = "restart")]
        restart: bool,
    },
    /// Register an app (deploy dir, config file, or executable)
    Compose {
        /// App dir, config file, or executable to scaffold from. `up` is
        /// reserved for the `compose up` subcommand — a project directory
        /// named `up` needs the file form (`compose up -f up/appkeeper.toml`
        /// or `compose ./up`)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// App name (default: the config's declared `name`, else the directory
        /// or executable name; `all` is reserved)
        #[arg(long = "name", value_name = "NAME")]
        name: Option<String>,
        /// Human-facing description
        #[arg(long = "desc", value_name = "TEXT")]
        desc: Option<String>,
        /// Restart policy for this app: no | on-failure | always | unless-stopped
        #[arg(long = "restart", value_parser = ["no", "on-failure", "always", "unless-stopped"])]
        restart: Option<String>,
        #[arg(long = "restart-backoff")]
        restart_backoff: Option<f64>,
        #[arg(long = "priority")]
        priority: Option<i32>,
        /// (scaffold) startup args as one string: --args "--port 8080"
        #[arg(long = "args")]
        args: Option<String>,
        /// (scaffold) environment variable K=V (repeatable)
        #[arg(long = "env")]
        envs: Vec<String>,
        /// (scaffold) working directory (default: current directory)
        #[arg(long = "workdir")]
        workdir: Option<PathBuf>,
        /// Apply this app right after registering
        #[arg(long = "apply")]
        apply: bool,
        /// The declarative `compose up` form (add-compose-up)
        #[command(subcommand)]
        sub: Option<ComposeSub>,
    },
    /// Unregister a standalone program (`<program>`) or a whole app
    /// (`<app>/all`); a program of an app cannot be removed on its own
    Remove {
        /// Target: `<program>` (standalone record) or `<app>/all` (whole app);
        /// a single token is a program name and `all` alone is reserved
        #[arg(value_name = "TARGET")]
        name: String,
    },
    /// Run an app declaration in this terminal as the current user (no daemon,
    /// nothing registered); Ctrl+C stops it. Unlike `ak compose up`, which
    /// registers the app with the daemon for long-running use, `ak dev` starts
    /// every declared program (even `restart = "no"`) and exits with the
    /// programs; no daemon or daemon config is required
    #[command(after_help = dev_after_help())]
    Dev {
        /// Project directory holding the declaration (default: `.`)
        #[arg(value_name = "DIR", default_value = ".")]
        dir: PathBuf,
        /// Declaration file (any name; default: <DIR>/appkeeper.toml)
        #[arg(short = 'f', long = "file", value_name = "FILE")]
        file: Option<PathBuf>,
        /// Value for a `${NAME}` placeholder in the declaration (repeatable,
        /// `NAME=VALUE`); `${NAME:-default}` carries its own fallback
        #[arg(short = 'e', long = "env", value_name = "NAME=VALUE")]
        envs: Vec<String>,
        /// Internal lifecycle logs on stderr (repeatable): `-v` = info
        /// (start/retry/exit), `-vv` = debug (adds the spawn plan). A set
        /// `RUST_LOG` always enables logging and overrides this count; the
        /// filter is never written to the process environment
        #[arg(short = 'v', long = "verbose", action = clap::ArgAction::Count)]
        verbose: u8,
        /// Do not serve the embedded web console at all: no listener, no URL,
        /// no browser. This only disables the console; the single-program
        /// output shape (pty when `ak dev`'s stdin+stdout are terminals, pipe
        /// otherwise) does not depend on it
        #[arg(long = "no-webui")]
        no_webui: bool,
        /// Serve the console and print its URL, but never open a browser
        /// (orthogonal to `--no-webui`)
        #[arg(long = "no-open")]
        no_open: bool,
    },
    /// Open the embedded web console in the system browser (daemon required)
    Webui {
        /// Print the full URL (with the bootstrap token in auto mode) and
        /// exit; never opens a browser
        #[arg(long = "print-url", conflicts_with = "json")]
        print_url: bool,
        /// Machine-readable output: {url, listen, auth, opened}; never opens
        /// a browser
        #[arg(long = "json")]
        json: bool,
    },
    /// Interactive shell client (supervisorctl style)
    Shell {
        /// Execute one command and exit
        #[arg(short = 'e', long = "exec")]
        cmd: Option<String>,
    },
}

/// The `compose up` subcommand family (add-compose-up D6). `up` is a reserved
/// first argument of `compose`: `ak compose up [dir]` brings a whole
/// `appkeeper.toml` declaration up through the daemon in one command.
#[derive(Subcommand, Debug)]
enum ComposeSub {
    /// Register and start every program of a `appkeeper.toml` via the daemon
    /// (daemon-first; the record lands at the app_dir top level)
    #[command(after_help = compose_up_after_help())]
    Up {
        /// Project directory holding the declaration (default: `.`)
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Declaration file (any name; default: <DIR>/appkeeper.toml)
        #[arg(short = 'f', long = "file", value_name = "FILE")]
        file: Option<PathBuf>,
        /// App name (default: the declared `[app] name`, else the declaration
        /// directory's name; `all` is reserved). The declaration is the single
        /// source of truth for `desc` (`[app] desc` / `[program.*] desc`).
        #[arg(long = "name", value_name = "NAME")]
        name: Option<String>,
        /// Skip the update confirmation (the non-interactive yes: stop, rewrite,
        /// restart on a same-name record)
        #[arg(long = "force")]
        force: bool,
        /// Value for a `${NAME}` placeholder in the declaration (repeatable,
        /// `NAME=VALUE`); `${NAME:-default}` carries its own fallback
        #[arg(short = 'e', long = "env", value_name = "NAME=VALUE")]
        envs: Vec<String>,
        /// Machine-readable output: the NDJSON frame stream is passed through
        #[arg(long = "json")]
        json: bool,
    },
}

/// The `daemon` subcommand family (control-plane + background-daemon specs).
/// `start` runs the supervisor; `install`/`uninstall` manage the OS service
/// registration (former `ak service` family, flags unchanged);
/// `shutdown` stops every program and exits the daemon over the control
/// plane (former top-level `shutdown`).
#[derive(Subcommand, Debug)]
enum DaemonCmd {
    /// Start the daemon (background by default)
    Start {
        /// Keep it attached to the terminal (Ctrl+C; SIGTERM/SIGQUIT on unix)
        #[arg(long = "foreground", conflicts_with = "service")]
        foreground: bool,
        /// Internal: run under the Windows SCM with this service name
        /// (set by the installer, never typed by hand)
        #[arg(long, value_name = "NAME", hide = true)]
        service: Option<String>,
    },
    /// Register appkeeper as a system service (root/admin required)
    Install {
        /// Start the service right after installing
        #[arg(long, visible_alias = "now")]
        start: bool,
        /// Overwrite an existing service/unit with different settings
        #[arg(long)]
        force: bool,
        /// Linux only: unit file path (default /etc/systemd/system/ak.service)
        #[arg(long, value_name = "PATH")]
        unit_file: Option<PathBuf>,
        /// Windows only: service name (default "ak")
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Service description (default "appkeeper process keeper")
        #[arg(long, value_name = "TEXT")]
        desc: Option<String>,
        /// Account to run the service as (Linux: User=; Windows: LocalSystem /
        /// LocalService / NetworkService)
        #[arg(long)]
        user: Option<String>,
        /// systemd Restart= policy
        #[arg(long, value_name = "POLICY", default_value_t = service::RestartPolicy::Always)]
        restart: service::RestartPolicy,
    },
    /// Unregister the appkeeper system service
    Uninstall {
        /// Linux only: unit file path to remove
        #[arg(long, value_name = "PATH")]
        unit_file: Option<PathBuf>,
        /// Windows only: service name (default "ak")
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
    },
    /// Stop all programs and exit the daemon
    Shutdown,
}

fn main() {
    // The old systemd ExecStart / Windows binPath `daemon --config <path>`
    // is a usage error now; intercept it first so the message also names the
    // unit regeneration (service-registration upgrade compatibility).
    reject_removed_daemon_old_form();
    // The daemon form of `run` was removed in favour of the explicit `daemon`
    // subcommand (daemon-subcommand spec). Intercepted before clap for the
    // same reason — the error must carry the per-form migration hint.
    reject_removed_run();
    // The `--app` flag was removed (add-standalone-programs D1/D6): `run`
    // names with `--name`, the management verbs address a positional target.
    // Intercepted so the error carries the migration hint instead of clap's
    // generic "unexpected argument" (control-plane spec).
    reject_removed_app_flag();
    // The `--id` flag was removed (unify-name-desc D1) in favour of `--name`
    // on compose / compose up / run; intercepted before clap so the message
    // names the successor.
    reject_removed_id_flag();
    // `compose up` rejects the content-tuning flags with a message that says
    // WHY (the declaration file is the only content source of truth) — clap
    // could only answer "unexpected argument", so this is intercepted first
    // (add-compose-up app-registry spec).
    reject_compose_up_tweak_flags();
    let cli = Cli::parse();
    let code = match dispatch(&cli) {
        Ok(()) => EXIT_OK,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            EXIT_ERROR
        }
    };
    std::process::exit(code);
}

/// The removed daemon form of `run` (design D2): the first subcommand token is
/// `run` and every other token is only the `-c/--config` flag (either position,
/// `--config=<path>` included) or `--detach` — no positional, no `--`/`--cmd`,
/// i.e. the old daemon signature. At least one such marker token is required:
/// bare `ak run` has no daemon marker, so it stays legal input and reaches
/// dispatch, which reports the "nothing to run" usage error (design D4).
/// Returns `Some(detach)` when the signature matches, `None` otherwise (client
/// forms and anything unknown are left to clap).
fn daemon_run_form(args: &[String]) -> Option<bool> {
    let mut detach = false;
    // Any daemon marker seen anywhere. Global flags may precede the subcommand
    // (`ak -c x.toml run` is the intercepted signature too — the config-only
    // form is intercepted in either position).
    let mut marker = false;
    // Tokens before the subcommand: global flags. Unknown flags are not ours
    // to judge (skipped without marking, like reject_removed_start does).
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--config" => {
                marker = true;
                i += 2; // skip the value (reject_removed_start's approach)
            }
            "--detach" => {
                marker = true;
                detach = true;
                i += 1;
            }
            _ if args[i].starts_with("--config=") => {
                marker = true;
                i += 1;
            }
            _ if args[i].starts_with('-') => i += 1,
            _ => break, // first non-flag token = the subcommand
        }
    }
    if args.get(i).map(String::as_str) != Some("run") {
        return None;
    }
    // Everything after `run` must be config/detach flags only: a positional,
    // `--`, `--cmd` or any other flag means a client form — never intercepted.
    let mut j = i + 1;
    while j < args.len() {
        match args[j].as_str() {
            "-c" | "--config" => {
                marker = true;
                j += 2;
            }
            "--detach" => {
                marker = true;
                detach = true;
                j += 1;
            }
            _ if args[j].starts_with("--config=") => {
                marker = true;
                j += 1;
            }
            _ => return None,
        }
    }
    if !marker {
        // Bare `run`: no daemon marker — not the daemon form (see design D4).
        return None;
    }
    Some(detach)
}

/// Argv snapshot for the pre-clap detectors (both are pure over this form so
/// their signatures are unit-testable).
fn argv() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The old systemd `ExecStart` / Windows SCM binPath signature
/// `daemon --config <path>`: after the `daemon` token every remaining token
/// is the `-c/--config` flag (either position, `--config=<path>` included)
/// or the hidden `--service <name>` marker the old binPath carried, with at
/// least one such marker so a truly bare `ak daemon` does not match.
///
/// This is the upgrade-compatibility form of service-registration: under the
/// new CLI it is a usage error (exit 2), and the message must additionally
/// point at `ak daemon install --force --now`. It is detected before clap
/// because `--service` no longer exists on bare `daemon`, so clap would
/// answer "unexpected argument" with no regeneration hint.
fn bare_daemon_old_unit_form(args: &[String]) -> bool {
    let mut marker = false;
    // A global `-c/--config` before the subcommand is the same old entry
    // (`ak -c <path> daemon` was the foreground daemon before this change).
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--config" => {
                marker = true;
                i += 2;
            }
            _ if args[i].starts_with("--config=") => {
                marker = true;
                i += 1;
            }
            _ if args[i].starts_with('-') => i += 1,
            _ => break, // first non-flag token = the subcommand
        }
    }
    if args.get(i).map(String::as_str) != Some("daemon") {
        return false;
    }
    let mut j = i + 1;
    while j < args.len() {
        match args[j].as_str() {
            "-c" | "--config" => {
                marker = true;
                j += 2;
            }
            _ if args[j].starts_with("--config=") => {
                marker = true;
                j += 1;
            }
            // The pre-change Windows binPath: `--service <NAME>`.
            "--service" => {
                marker = true;
                j += 2;
            }
            _ => return false,
        }
    }
    marker
}

/// Exit-2 interception of the old `daemon --config <path>` entry
/// (service-registration upgrade compatibility): prints the bare-`daemon`
/// usage error with the unit-regeneration hint instead of clap's generic
/// "unexpected argument" answer.
fn reject_removed_daemon_old_form() {
    if bare_daemon_old_unit_form(&argv()) {
        eprintln!("ak: error: {}", daemon_usage_error(true));
        std::process::exit(EXIT_CONFIG);
    }
}

/// Exit-2 interception of the removed daemon form of `run`, with per-form
/// hints (control-plane spec + design D7): the detached form points at
/// `ak daemon start`; the bare/config-only form (the systemd old-ExecStart
/// signature) additionally tells the operator to regenerate the unit.
fn reject_removed_run() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let Some(detach) = daemon_run_form(&args) else {
        return;
    };
    eprintln!("ak: error: {}", removed_run_hint(detach));
    std::process::exit(EXIT_CONFIG);
}

/// The per-form message of the removed daemon `run` (control-plane spec):
/// `--detach` points at the background `ak daemon start`; the config-only
/// form is also the old systemd `ExecStart`, so it names the foreground form
/// that replaces it and the command that regenerates the unit.
fn removed_run_hint(detach: bool) -> String {
    if detach {
        "the daemon form of `run` has been removed — use \
         `ak daemon start` to start the daemon in the background"
            .to_string()
    } else {
        "the daemon form of `run` has been removed — use `ak daemon start` \
         for the background daemon or `ak daemon start --foreground` to run it in the \
         foreground. a systemd unit with the old ExecStart must be regenerated: \
         ak daemon install --force --now"
            .to_string()
    }
}

/// The verbs whose target grammar replaced the `--app` flag
/// (add-standalone-programs D6): `run` names with `--name`, the management
/// verbs address a positional target.
const TARGET_GRAMMAR_VERBS: [&str; 6] = ["start", "stop", "restart", "apply", "remove", "run"];

/// The first positional token (global `-c/--config` flags skipped) when it
/// is one of [`TARGET_GRAMMAR_VERBS`]; `None` for any other argv. Pure so the
/// interception is unit-testable.
fn target_grammar_verb(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--config" => i += 2,
            _ if args[i].starts_with("--config=") => i += 1,
            _ if args[i].starts_with('-') => i += 1,
            _ => break,
        }
    }
    let verb = args.get(i)?.as_str();
    TARGET_GRAMMAR_VERBS.contains(&verb).then_some(verb)
}

/// True when `--app`/`--app=<value>` appears before the `--` terminator of
/// one management verb (after `--` it belongs to a `run` command line and is
/// passed through untouched).
fn removed_app_flag_form(args: &[String]) -> Option<&str> {
    let verb = target_grammar_verb(args)?;
    let start = args
        .iter()
        .position(|a| a.as_str() == verb)
        .map(|i| i + 1)
        .unwrap_or(0);
    let mut j = start;
    while j < args.len() {
        let tok = args[j].as_str();
        if tok == "--" {
            return None;
        }
        if tok == "--app" || tok.starts_with("--app=") {
            return Some(verb);
        }
        j += 1;
    }
    None
}

/// The migration hint for the removed `--app` flag (add-standalone-programs
/// D1/D6): `run` registers a standalone program by `--name`; the management
/// verbs take the target positionally.
fn removed_app_flag_hint(verb: &str) -> String {
    if verb == "run" {
        "`--app` has been removed — `run` registers a standalone program; \
         use `--name <program>`"
            .to_string()
    } else {
        format!(
            "`--app` has been removed — `{verb}` takes a positional target: \
             `<program> | <app>/<program> | <app>/all` (a whole app is `<app>/all`)"
        )
    }
}

/// Exit-2 interception of the removed `--app` flag (add-standalone-programs
/// D1/D6).
fn reject_removed_app_flag() {
    let args = argv();
    let Some(verb) = removed_app_flag_form(&args) else {
        return;
    };
    eprintln!("ak: error: {}", removed_app_flag_hint(verb));
    std::process::exit(EXIT_CONFIG);
}

/// The verbs whose naming flag is `--name` now (unify-name-desc D1): the
/// removed `--id` must be refused before clap, so the message names its
/// successor instead of clap's generic "unexpected argument".
const RENAMED_ID_VERBS: [&str; 2] = ["compose", "run"];

/// True when `--id`/`--id=<value>` appears among one renamed verb's flags
/// (before the `--` terminator of a `run` command line; after it the trailing
/// splitter owns the refusal). Plain-name flags of other verbs are ignored.
fn removed_id_flag_form(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--config" => i += 2,
            _ if args[i].starts_with("--config=") => i += 1,
            _ if args[i].starts_with('-') => i += 1,
            _ => break,
        }
    }
    let verb = RENAMED_ID_VERBS
        .iter()
        .copied()
        .find(|v| args.get(i).map(String::as_str) == Some(*v))?;
    let mut j = i + 1;
    while j < args.len() {
        let tok = args[j].as_str();
        if tok == "--" {
            return None;
        }
        if tok == "--id" || tok.starts_with("--id=") {
            return Some(verb);
        }
        j += 1;
    }
    None
}

/// The migration hint for the removed `--id` flag (unify-name-desc D1).
fn removed_id_flag_hint(verb: &str) -> String {
    if verb == "run" {
        "`--id` has been removed — use `--name <program>`".to_string()
    } else {
        "`--id` has been removed — the app name IS the registration record's file name; \
         use `--name <app>`"
            .to_string()
    }
}

/// Exit-2 interception of the removed `--id` flag.
fn reject_removed_id_flag() {
    let args = argv();
    let Some(verb) = removed_id_flag_form(&args) else {
        return;
    };
    eprintln!("ak: error: {}", removed_id_flag_hint(verb));
    std::process::exit(EXIT_CONFIG);
}

/// The bare-`daemon` usage error (exit 2): names all four subcommands.
/// `old_unit` marks the `daemon --config <path>` signature — the previous
/// systemd `ExecStart`, which lands here now that bare `daemon` is a usage
/// error (service-registration spec: upgrade compatibility). That form
/// additionally points at `ak daemon install --force --now`.
fn daemon_usage_error(old_unit: bool) -> String {
    let base = "`daemon` needs a subcommand: start | install | uninstall | shutdown \
                (see `ak daemon --help`)";
    if old_unit {
        format!(
            "{base}\n      a systemd unit with the old ExecStart (`daemon --config <path>`) \
             must be regenerated: ak daemon install --force --now"
        )
    } else {
        base.to_string()
    }
}

// -- compose up: pre-clap interception + CLI helpers (add-compose-up) ---------

/// The content-tuning flags the `compose` path form carries and `compose up`
/// MUST refuse (app-registry spec: the declaration file is the single content
/// source of truth).
const COMPOSE_UP_TWEAK_FLAGS: [&str; 7] = [
    "--restart",
    "--restart-backoff",
    "--priority",
    "--args",
    "--env",
    "--workdir",
    "--apply",
];

/// Which tokens of the argv after the `compose` token belong to the `up`
/// subcommand form: the first positional-looking token after `compose`
/// (global `-c/--config` flags and compose's own flag tokens skipped with
/// their values) is exactly `up`. `None` when the argv is some other
/// `compose` form — the path dispatch's business, never intercepted.
fn compose_up_form_end(args: &[String]) -> Option<usize> {
    let mut i = 0;
    // Tokens before the subcommand: global flags (rejected-removed-form style).
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--config" => i += 2,
            _ if args[i].starts_with("--config=") => i += 1,
            _ if args[i].starts_with('-') => i += 1,
            _ => break,
        }
    }
    if args.get(i).map(String::as_str) != Some("compose") {
        return None;
    }
    // After `compose`: flag tokens (with their values for the value-taking
    // path-form flags), then the first positional decides.
    let mut j = i + 1;
    while j < args.len() {
        match args[j].as_str() {
            "--id" | "--name" | "--desc" | "--restart" | "--restart-backoff" | "--args"
            | "--env" | "--workdir" => j += 2, // flag + its value
            _ if args[j].starts_with("--id=")
                || args[j].starts_with("--name=")
                || args[j].starts_with("--desc=")
                || args[j].starts_with("--env=") =>
            {
                j += 1
            }
            _ if args[j].starts_with('-') => j += 1,
            _ => break,
        }
    }
    (args.get(j).map(String::as_str) == Some("up")).then_some(j + 1)
}

/// The `compose up` command line's content-tuning flags (empty when the form
/// does not match or the flags are all legal). Pure so the parse tests can
/// drive every branch (add-compose-up task 4.1).
fn compose_up_tweak_flags(args: &[String]) -> Vec<String> {
    let Some(mut i) = compose_up_form_end(args) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    while i < args.len() {
        let tok = args[i].as_str();
        match tok {
            // Value-taking flags: skip the value so a file named `--restart`
            // is not misread (`--name`/`--desc` are refused separately).
            "-f" | "--file" | "--id" | "--name" | "--desc" => i += 2,
            _ if tok.starts_with("--file=")
                || tok.starts_with("--id=")
                || tok.starts_with("--name=")
                || tok.starts_with("--desc=") =>
            {
                i += 1
            }
            other => {
                let flag = other.split('=').next().unwrap_or(other);
                if COMPOSE_UP_TWEAK_FLAGS.contains(&flag) && !found.iter().any(|f| f == flag) {
                    found.push(flag.to_string());
                }
                i += 1;
            }
        }
    }
    found
}

/// The usage error for content-tuning flags on `compose up` (app-registry
/// spec: 说明 up 不接受内容微调旗标，配置内容只能改声明文件).
fn compose_up_tweak_error(flags: &[String]) -> String {
    format!(
        "`compose up` does not accept content-tuning flags ({}) — the declaration file \
         ({}) is the single source of truth: edit it and run `compose up` again",
        flags.join(", "),
        config::DECLARATION_FILE
    )
}

/// after-help for `ak dev` (discovery rule names the declaration file).
fn dev_after_help() -> String {
    format!(
        "Discovery: <DIR>/{} only — no upward search, or \
`-f <file>` for any file name. The declaration file is the single source of truth; \
content/registration flags (--restart/--name/--desc/--force/--json/...) are refused as \
unknown arguments (exit 2).\n\n`restart = \"no\"` (the built-in default) here only means \
\"do not restart after an exit\"; the program is still started.\n\nWeb console: served \
on a system-assigned 127.0.0.1 port with a fresh per-run token; the bootstrap URL \
(`http://127.0.0.1:<port>/?token=...`) is printed before the browser open attempt \
(which only warns on failure). `--no-open` keeps the URL but never opens a browser; \
`--no-webui` disables the console entirely (no listener, no URL, no browser).\n\n\
Program output: a single program follows `ak dev`'s own stdin and stdout. When both \
are terminals the child runs on a pty in its own session/process group (the child sees \
TTYs, `ak dev` forwards stdin bytes and window size/SIGWINCH, and restores the terminal \
termios on exit or error); otherwise stdin is inherited and stdout/stderr are pipes (the \
child sees no TTYs). Output is always echoed live to this terminal (single program: raw \
bytes, no prefix; multiple programs: `[<name>] ` per line) and pumped into bounded \
in-memory ring buffers for the console. `--no-webui` only disables the console and does \
not change this shape.\n\n\
Program logs: dev defaults to `log.file = false` (no files written). With `log.file = \
true` (declaration or `[app-default]`), each program writes \
`{{declaration dir}}/.appkeeper/logs/{{name}}.out.log` and `.err.log` and rotates by \
`log.max_size`/`log.keep`; the daemon `log_dir` is never touched. Each program's \
stdout/stderr share one ring byte budget (default 2MB; `log.buffer_size` overrides).\n\n\
Process tree: every program runs in its own process group (a pty single program is a \
new session/process group). Stopping sends SIGTERM to the whole group and waits for the \
direct child to be reaped and the group to be empty up to `stop_timeout`, then sends \
SIGKILL to the group and waits for it to empty; a natural exit also cleans residual \
descendants. SIGINT/SIGQUIT are forwarded to live program groups before shutdown, and \
stopping exits 130.\n\n\
`-v` / `-vv` enable internal lifecycle logs (info / debug); a set `RUST_LOG` always wins.",
        config::DECLARATION_FILE
    )
}

/// after-help for `compose up` (discovery rule names the declaration file).
fn compose_up_after_help() -> String {
    format!(
        "Lookup: <DIR>/{} only — no upward search. The word `up` \
is reserved, so a project directory named `up` cannot be the positional: pass \
`-f up/{}` (or register it with `ak compose ./up`).\n\nContent \
tuning flags (--restart/--priority/...) are refused here — the declaration file \
is the single source of truth.",
        config::DECLARATION_FILE,
        config::DECLARATION_FILE
    )
}

/// The identity flags `compose up` refuses: `--desc` rides the declaration
/// file's `[app]` / `[program.*]` tables (app-registry spec). `--name` is the
/// app name and stays legal.
const COMPOSE_UP_IDENTITY_FLAGS: [&str; 1] = ["--desc"];

/// The removed `--id` on the `compose up` form (either position). Reported
/// with its own hint; `reject_removed_id_flag` normally intercepts it before
/// clap, but the scanner keeps the form self-consistent.
fn compose_up_removed_id_flags(args: &[String]) -> Vec<String> {
    if compose_up_form_end(args).is_none() {
        return Vec::new();
    }
    args.iter()
        .any(|t| t == "--id" || t.starts_with("--id="))
        .then(|| vec!["--id".to_string()])
        .unwrap_or_default()
}

/// The identity flags present on the `compose up` form (empty when the form
/// does not match). Both positions count: `compose --name X up` and
/// `compose up --name X` are the same usage error.
fn compose_up_identity_flags(args: &[String]) -> Vec<String> {
    let Some(up_end) = compose_up_form_end(args) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for tok in &args[..up_end] {
        let flag = tok.split('=').next().unwrap_or(tok);
        if COMPOSE_UP_IDENTITY_FLAGS.contains(&flag) && !found.iter().any(|f| f == flag) {
            found.push(flag.to_string());
        }
    }
    let mut i = up_end;
    while i < args.len() {
        let tok = args[i].as_str();
        match tok {
            // Skip the values of the legal value-taking flags.
            "-f" | "--file" | "--name" | "-e" | "--env" | "--id" => i += 2,
            _ if tok.starts_with("--file=")
                || tok.starts_with("--name=")
                || tok.starts_with("--env=")
                || tok.starts_with("--id=") =>
            {
                i += 1
            }
            other => {
                let flag = other.split('=').next().unwrap_or(other);
                if COMPOSE_UP_IDENTITY_FLAGS.contains(&flag) && !found.iter().any(|f| f == flag) {
                    found.push(flag.to_string());
                }
                i += 1;
            }
        }
    }
    found
}

/// The usage error for identity flags on `compose up` (app-registry spec:
/// `desc` is declaration content, not a CLI override; `--name` is the app
/// name and stays legal).
fn compose_up_identity_error(flags: &[String]) -> String {
    format!(
        "`compose up` does not accept {} — set the desc in the declaration file's \
         `[app]` / `[program.*]` tables (`desc`), then run `compose up` again",
        flags.join(", ")
    )
}

/// The usage error the `compose up` form deserves, if any: the removed `--id`
/// first (its own hint), then identity flags, then content-tuning flags.
fn compose_up_flag_error(args: &[String]) -> Option<String> {
    if !compose_up_removed_id_flags(args).is_empty() {
        return Some(removed_id_flag_hint("compose up"));
    }
    let identity = compose_up_identity_flags(args);
    if !identity.is_empty() {
        return Some(compose_up_identity_error(&identity));
    }
    let tweaks = compose_up_tweak_flags(args);
    (!tweaks.is_empty()).then(|| compose_up_tweak_error(&tweaks))
}

/// Exit-2 interception of the tweak flags on the `compose up` form.
fn reject_compose_up_tweak_flags() {
    let args = argv();
    let Some(msg) = compose_up_flag_error(&args) else {
        return;
    };
    eprintln!("ak: error: {msg}");
    std::process::exit(EXIT_CONFIG);
}

/// Platform default location for the daemon config. harden-daemon-autostart
/// 5.1: on Windows the machine-level `%ProgramData%\appkeeper\daemon.toml`
/// is the default, with the old `%APPDATA%` path kept as a read fallback for
/// existing installs; the resolution (and its pure core) lives in
/// `config::resolve_default_config_path`.
pub(crate) fn default_config_path() -> PathBuf {
    config::resolve_default_config_path(&config::ConfigPathEnv::capture())
}

fn config_path_of(cli: &Cli) -> PathBuf {
    cli.config.clone().unwrap_or_else(default_config_path)
}

fn dispatch(cli: &Cli) -> Result<()> {
    // Client subcommands don't reach the daemon's logger init; without
    // this, warnings from the registry/config layers would be dropped
    // silently. `daemon` (and bare `appkeeper`) init their own logger from
    // the config's log_level.
    if !matches!(
        &cli.cmd,
        None | Some(Cmd::Run { .. }) | Some(Cmd::Daemon { .. }) | Some(Cmd::Dev { .. })
    ) {
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .try_init()
            .ok();
    }
    let config_path = config_path_of(cli);
    match &cli.cmd {
        Some(Cmd::Daemon { cmd }) => match cmd {
            None => {
                // Bare `ak daemon` is a usage error (exit 2) that lists the
                // four subcommands (background-daemon spec). The old
                // `daemon --config <path>` forms never reach here: they are
                // intercepted before clap with the unit-regeneration hint
                // (`reject_removed_daemon_old_form`).
                eprintln!("ak: error: {}", daemon_usage_error(false));
                std::process::exit(EXIT_CONFIG);
            }
            Some(DaemonCmd::Start {
                foreground,
                service,
            }) => {
                if *foreground {
                    run_daemon(&config_path, service.as_deref())
                } else {
                    // Background is the default (the former `--detach`
                    // semantics); `--service` implies the service-managed
                    // foreground entry.
                    match service {
                        Some(name) => run_daemon(&config_path, Some(name)),
                        None => run_background(&config_path),
                    }
                }
            }
            Some(DaemonCmd::Install {
                start,
                force,
                unit_file,
                name,
                desc,
                user,
                restart,
            }) => {
                let opts = service::ServiceOptions {
                    unit_file: unit_file.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    user: user.clone(),
                    force: *force,
                    start: *start,
                    restart: *restart,
                };
                service::install(&config_path, &opts)
            }
            Some(DaemonCmd::Uninstall { unit_file, name }) => {
                let opts = service::ServiceOptions {
                    unit_file: unit_file.clone(),
                    name: name.clone(),
                    desc: None,
                    user: None,
                    force: false,
                    start: false,
                    restart: service::RestartPolicy::Always,
                };
                service::uninstall(&config_path, &opts)
            }
            Some(DaemonCmd::Shutdown) => client_cmd(&config_path, |c| {
                let v = c.shutdown()?;
                println!(
                    "{}",
                    v.get("result")
                        .and_then(|r| r.as_str())
                        .unwrap_or("shutting down")
                );
                Ok(())
            }),
        },
        Some(Cmd::Run {
            cmd,
            cmd_str,
            name,
            desc,
            restart,
            restart_backoff,
            envs,
            workdir,
            force,
            json,
        }) => {
            let adhoc = !cmd.is_empty() || cmd_str.is_some();
            if !adhoc {
                // Design D4 / control-plane spec: `run` is the ad-hoc
                // registration verb only. clap cannot express "one of the two
                // forms", so the bare form is reported here.
                eprintln!(
                    "ak: error: nothing to run — `run` registers a new command line; use one of:\n  {}",
                    run_client_forms_hint()
                );
                std::process::exit(EXIT_CONFIG);
            }
            run_adhoc(
                &config_path,
                cmd,
                cmd_str.as_deref(),
                name.as_deref(),
                desc.as_deref(),
                restart.as_deref(),
                *restart_backoff,
                envs,
                workdir.as_deref(),
                *force,
                *json,
            )
        }
        Some(Cmd::Start { app, program, json }) => {
            match parse_target_or_exit(app, program.as_deref()) {
                Target::Program(p) => {
                    program_scoped_cmd(&config_path, None, &p, StartVerb::Start, *json)
                }
                Target::AppProgram { app, program } => {
                    program_scoped_cmd(&config_path, Some(&app), &program, StartVerb::Start, *json)
                }
                Target::AppAll(app) => fanout_cmd(&config_path, &app, "start", *json),
            }
        }
        None => {
            // Bare `ak` is a legal exploratory call (design D1): print the
            // full help to stdout and exit 0. Not clap's
            // arg_required_else_help — that goes to stderr with exit 2.
            let mut cmd = Cli::command();
            let _ = cmd.print_help();
            Ok(())
        }
        Some(Cmd::Validate { path }) => validate(&config_path, path.as_deref()),
        Some(Cmd::Config {
            set,
            get,
            delete,
            edit,
            init,
            reload,
        }) => {
            if set.is_empty() && get.is_empty() && delete.is_empty() && !*edit && !*init && !*reload
            {
                // `ak config` with no action flag prints its own usage
                // and exits 0 (a global --config alone must stay legal, so
                // clap's arg_required_else_help does not apply here).
                let mut cmd = Cli::command();
                let sub = cmd
                    .find_subcommand_mut("config")
                    .expect("config subcommand exists");
                println!("{}", sub.render_help());
                return Ok(());
            }
            let code = config_cmd(&config_path, set, get, delete, *edit, *init, *reload)?;
            if code != EXIT_OK {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(Cmd::Ps { all, out }) => ps_cmd(&config_path, *all, out),
        Some(Cmd::Pid { name }) => client_cmd(&config_path, |c| {
            let v = c.program(name)?;
            match v.get("pid") {
                Some(pid) if !pid.is_null() => println!("{pid}"),
                _ => println!("not running"),
            }
            Ok(())
        }),
        Some(Cmd::Stop { app, program }) => match parse_target_or_exit(app, program.as_deref()) {
            Target::Program(p) => {
                program_scoped_cmd(&config_path, None, &p, StartVerb::Stop, false)
            }
            Target::AppProgram { app, program } => {
                program_scoped_cmd(&config_path, Some(&app), &program, StartVerb::Stop, false)
            }
            Target::AppAll(app) => fanout_cmd(&config_path, &app, "stop", false),
        },
        Some(Cmd::Restart { app, program }) => {
            match parse_target_or_exit(app, program.as_deref()) {
                Target::Program(p) => {
                    program_scoped_cmd(&config_path, None, &p, StartVerb::Restart, false)
                }
                Target::AppProgram { app, program } => program_scoped_cmd(
                    &config_path,
                    Some(&app),
                    &program,
                    StartVerb::Restart,
                    false,
                ),
                Target::AppAll(app) => fanout_cmd(&config_path, &app, "restart", false),
            }
        }
        Some(Cmd::Action { program, name }) => custom_action_cmd(&config_path, program, name),
        Some(Cmd::Signal { program, signal }) => client_cmd(&config_path, |c| {
            let v = c.signal(program, signal)?;
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("delivered")
            );
            Ok(())
        }),
        Some(Cmd::Apply {
            app,
            program,
            restart,
        }) => {
            // Bare `ak apply` is the full scope; otherwise the unified target
            // grammar decides (D6). `all` alone is a usage error there.
            let (scope_app, scope_program) = match app {
                None => (None, None),
                Some(first) => match parse_target_or_exit(first, program.as_deref()) {
                    Target::Program(p) => (None, Some(p)),
                    Target::AppProgram { app, program } => (Some(app), Some(program)),
                    Target::AppAll(app) => (Some(app), None),
                },
            };
            let config = client::load_config(&config_path)?;
            let c = client::Client::from_config(&config);
            match c.apply(scope_app.as_deref(), scope_program.as_deref(), *restart) {
                Ok(v) => {
                    println!(
                        "{}",
                        v.get("result")
                            .and_then(|r| r.as_str())
                            .unwrap_or("applied")
                    );
                    Ok(())
                }
                Err(e) => {
                    eprintln!("ak: error: {e:#}");
                    // A single token is a program name; if it only names an
                    // app, the fix is `<app>/all` (D6).
                    if let Some(p) = &scope_program {
                        eprint_app_all_hint(p, &e);
                    }
                    std::process::exit(client::exit_code_of(&e));
                }
            }
        }
        Some(Cmd::Log {
            names,
            tail,
            follow,
            stream,
        }) => client_cmd(&config_path, |c| log_cmd(c, names, *tail, *follow, stream)),
        Some(Cmd::Compose {
            sub:
                Some(ComposeSub::Up {
                    dir,
                    file,
                    name,
                    force,
                    envs,
                    json,
                }),
            name: pre_name,
            ..
        }) => compose_up_cmd(
            &config_path,
            dir.as_deref(),
            file.as_deref(),
            name.as_deref().or(pre_name.as_deref()),
            *force,
            envs,
            *json,
        ),
        Some(Cmd::Compose {
            path,
            name,
            desc,
            restart,
            restart_backoff,
            priority,
            args,
            envs,
            workdir,
            apply: apply_now,
            sub: None,
        }) => {
            let config = client::load_config(&config_path)?;
            let config_dir = config_dir_of(&config_path);

            // v0.1 single-file configs are recognized and converted first
            // (only real .toml candidates — anything else may be a binary
            // executable destined for the scaffold flow).
            let mut target = path.clone();
            if path.is_file() && path.extension().map(|x| x == "toml").unwrap_or(false) {
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                if config::looks_legacy(&text) {
                    let imp = config::import_legacy(&path)?;
                    println!(
                        "legacy config imported as app {:?}: {} generated (source kept untouched)",
                        imp.app_name,
                        imp.new_file.display()
                    );
                    if !imp.daemon_hint.is_empty() {
                        eprintln!(
                            "note: [daemon] settings ({}) belong in the daemon config; move them manually",
                            imp.daemon_hint.join(", ")
                        );
                    }
                    target = imp.new_file;
                }
            }

            let env = match parse_envs(envs) {
                Ok(e) => e,
                Err(code) => std::process::exit(code),
            };
            let restart_policy = match restart.as_deref().map(config::parse_restart_cli) {
                Some(Ok(v)) => Some(v),
                Some(Err(e)) => {
                    eprintln!("ak: error: {e}");
                    std::process::exit(EXIT_CONFIG);
                }
                None => None,
            };

            let opts = AddOptions {
                name: name.clone(),
                desc: desc.clone(),
                restart: restart_policy,
                restart_backoff: *restart_backoff,
                priority: *priority,
                args: args.clone(),
                args_argv: None,
                env: if env.is_empty() { None } else { Some(env) },
                workdir: workdir.clone(),
            };
            let result = registry::add(&config, &config_dir, &target, &opts)?;
            print_add_result(&result);
            sync_if_online(&config)?;

            if *apply_now {
                match apply_after_add(&config, &config_path, &result.app) {
                    AddApplyOutcome::Applied(text) => println!("{text}"),
                    AddApplyOutcome::Failed(msg, code) => {
                        eprintln!("ak: error: {msg}");
                        std::process::exit(code);
                    }
                }
            }
            Ok(())
        }
        Some(Cmd::Remove { name }) => remove_cmd(&config_path, name),
        Some(Cmd::Dev {
            dir,
            file,
            envs,
            verbose,
            no_webui,
            no_open,
        }) => dev_cmd(
            cli.config.as_deref(),
            dir,
            file.as_deref(),
            envs,
            *verbose,
            *no_webui,
            *no_open,
        ),
        Some(Cmd::Webui { print_url, json }) => webui_cmd(&config_path, *print_url, *json),
        Some(Cmd::Shell { cmd }) => shell::run(&config_path, cmd.as_deref()),
    }
}

/// Parse `--env K=V` pairs (repeatable, last wins). A missing `=` or an empty
/// key is a config-level error; the caller exits with [`EXIT_CONFIG`].
fn parse_envs(
    envs: &[String],
) -> std::result::Result<std::collections::BTreeMap<String, String>, i32> {
    let mut env = std::collections::BTreeMap::new();
    for kv in envs {
        let (k, v) = match kv.split_once('=') {
            Some(pair) => pair,
            None => {
                eprintln!("ak: error: --env expects K=V, got {kv:?}");
                return Err(EXIT_CONFIG);
            }
        };
        if k.trim().is_empty() {
            eprintln!("ak: error: --env key must not be empty: {kv:?}");
            return Err(EXIT_CONFIG);
        }
        env.insert(k.to_string(), v.to_string());
    }
    Ok(env)
}

/// Print the full non-interactive report of one `registry::add` result.
fn print_add_result(result: &registry::AddResult) {
    if result.scaffolded {
        println!("generated {}", result.file.display());
        println!("app[{}] program[{}]", result.app, result.program);
        if let Some(desc) = &result.desc {
            println!("  desc:     {desc}");
        }
        println!("  command:  {}", result.command);
        if result.args.is_empty() {
            println!("  args:     (none)");
        } else {
            println!("  args:     {}", shell_join(&result.args));
        }
        if result.env.is_empty() {
            println!("  env:      (none)");
        } else {
            let kv: Vec<String> = result.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            println!("  env:      {}", kv.join(" "));
        }
        println!("  work_dir: {}", result.work_dir.display());
        if result.changed {
            println!(
                "changed: run `ak apply {}` (or bare `ak apply`) to take effect",
                result.app
            );
        } else {
            println!("no change: generated config is already up to date");
        }
    } else {
        println!("app[{}] registered", result.app);
        if let Some(desc) = &result.desc {
            println!("  desc:     {desc}");
        }
    }
}

/// One output line of `log`: multi-program output carries a `[name] ` prefix,
/// single-program output is byte-identical to the legacy form (no prefix).
fn format_log_line(name: &str, line: &str, multi: bool) -> String {
    if multi {
        format!("[{name}] {line}")
    } else {
        line.to_string()
    }
}

/// `ak log <name...>`: multi-program aggregation. A single program keeps
/// the byte-identical legacy output (no prefix); multiple programs get a
/// `[name] ` line prefix and, in follow mode, concurrent connections.
fn log_cmd(
    c: &client::Client,
    names: &[String],
    tail: usize,
    follow: bool,
    stream: &str,
) -> Result<()> {
    let streams: Vec<&str> = if stream == "both" {
        vec!["out", "err"]
    } else {
        vec![stream]
    };
    let multi = names.len() > 1;
    if follow {
        // Concurrent connections, line-buffered, serialized through one
        // stdout lock so interleaved lines never tear (design D8).
        let out = std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout()));
        let mut handles = Vec::new();
        for name in names {
            for s in &streams {
                let c = c.clone();
                let name = name.clone();
                let s = s.to_string();
                let out = out.clone();
                handles.push(std::thread::spawn(move || -> Result<()> {
                    use std::io::Write;
                    c.follow_lines(&name, &s, |line| {
                        let mut w = out.lock().unwrap();
                        let r = writeln!(&mut *w, "{}", format_log_line(&name, line, multi));
                        let _ = w.flush();
                        r.is_ok()
                    })
                }));
            }
        }
        for h in handles {
            match h.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e),
                Err(_) => bail!("a log follower thread panicked"),
            }
        }
        return Ok(());
    }
    // Non-follow: per program, in argument order; `both` prints out then err.
    for name in names {
        for s in &streams {
            for line in c.log_tail(name, s, tail)? {
                println!("{}", format_log_line(name, &line, multi));
            }
        }
    }
    Ok(())
}

/// `ak daemon start` (background default): spawn the daemon detached and
/// report once it is serving (background-daemon spec). Non-zero exit on
/// timeout / bind conflict, naming the background log.
///
/// An already-serving instance is a bind conflict for this entry point: the
/// spec's「端口已占用时报错」scenario requires a non-zero exit and a message
/// naming the existing instance (no second process is started). The
/// `Ready { already_online }` outcome stays a success for the implicit
/// pull-up (`compose --apply`, `daemonize::ensure_daemon`), which treats a
/// healthy daemon as "nothing to do" — only this explicit entry maps it to an
/// error.
fn run_background(config_path: &Path) -> Result<()> {
    let config = client::load_config(config_path)?;
    let config_dir = config_dir_of(config_path);
    match daemonize::ensure_daemon(&config, config_path, &config_dir) {
        daemonize::SpawnOutcome::Ready { already_online } => {
            let endpoint = config
                .control_endpoint()
                .map(|e| e.display())
                .unwrap_or_else(|_| config.daemon.socket.to_string_lossy().into_owned());
            if already_online {
                eprintln!(
                    "ak: error: another daemon is already running on control endpoint {endpoint} \
                     (control endpoint already in use); no second instance was started — \
                     use `ak ps` to inspect it or `ak daemon shutdown` to stop it"
                );
                std::process::exit(EXIT_ERROR);
            }
            println!("daemon running in the background on control endpoint {endpoint}");
            println!(
                "logs: {}",
                daemonize::daemon_log_path(&config, &config_dir).display()
            );
            Ok(())
        }
        daemonize::SpawnOutcome::TimedOut { log_path } => {
            eprintln!(
                "ak: error: the daemon did not become ready; see {} \
                 (a control-endpoint conflict is likely — check `ak ps`)",
                log_path.display()
            );
            std::process::exit(EXIT_ERROR);
        }
    }
}

/// Local registration rows for `ps` (name / config object / description /
/// origin marker). Broken records are filtered out (`ListedApp::good`), the
/// same semantics the former `list` verb had.
fn ps_registry_rows(config: &DaemonConfig, config_dir: &Path) -> Result<Vec<shell::RegistryRow>> {
    Ok(
        registry::ListedApp::good(registry::list(config, config_dir)?)
            .into_iter()
            .map(|a| shell::RegistryRow {
                name: a.name,
                path: a.path.display().to_string(),
                description: a.desc,
                origin: a.origin,
            })
            .collect(),
    )
}

/// The `/v1` projection's program rows grouped by app name: the set of apps
/// the daemon knows about (the authoritative half of the `--all` join).
fn projection_apps(v: &serde_json::Value) -> std::collections::BTreeSet<String> {
    v.get("programs")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.get("app").and_then(|a| a.as_str()))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a failed `/v1/status` call degrades `ps` to the local registry
/// view instead of exiting: only `--all` degrades, and only when the daemon
/// genuinely is not there (control-plane spec: `ps --all` offline exits 0; a
/// plain `ps` stays at exit 3). A permission-denied endpoint or a rejected TCP
/// credential proves a daemon IS serving, so neither may be reported as the
/// offline degradation.
fn ps_degrades_to_registry(all: bool, err: &anyhow::Error) -> bool {
    all && client::is_unreachable(err)
}

/// `ak ps` (control-plane spec): online-only by default (offline exits 3 via
/// the client error class); `--all` joins the local registry with the `/v1`
/// projection (online: the projection is authoritative, the registry supplies
/// only apps it does not cover) or degrades to the registry listing with a
/// daemon-offline note (exit 0). `--out json` prints the `GET /v1/status`
/// projection; `--all` adds a `registry` array for the apps the projection
/// does not cover, and the offline degradation prints that array alone.
fn ps_cmd(config_path: &Path, all: bool, out: &str) -> Result<()> {
    let config = client::load_config(config_path)?;
    let config_dir = config_dir_of(config_path);
    // The default view is served by the daemon projection alone (including
    // DESCRIPTION, which the projection carries): reading the local registry
    // here would make a read-only online query depend on — and leak warnings
    // from — an unrelated on-disk scan. `--all` is the only view that merges
    // the registry, and its offline degradation is registry-sourced by
    // definition.
    let registry_rows = if all {
        ps_registry_rows(&config, &config_dir)?
    } else {
        Vec::new()
    };
    let descriptions: std::collections::BTreeMap<String, String> = registry_rows
        .iter()
        .filter_map(|r| r.description.clone().map(|d| (r.name.clone(), d)))
        .collect();
    let c = client::Client::from_config(&config);
    let status = match c.status() {
        Ok(v) => Some(v),
        Err(e) => {
            // Plain `ps` keeps the script contract (exit 3); `--all`
            // degrades to the local registry view and exits 0. Only the
            // daemon-unreachable class degrades — a caller fixable error
            // (e.g. a malformed config answer) must not be masked.
            if !ps_degrades_to_registry(all, &e) {
                eprintln!("ak: error: {e:#}");
                std::process::exit(client::exit_code_of(&e));
            }
            eprintln!("note: {e:#}");
            None
        }
    };

    if out == "json" {
        match status {
            Some(mut v) => {
                if all {
                    let known = projection_apps(&v);
                    let registry: Vec<serde_json::Value> = registry_rows
                        .iter()
                        .filter(|r| !known.contains(&r.name))
                        .map(|r| {
                            serde_json::json!({
                                "name": r.name,
                                "config_path": r.path,
                                "description": r.description,
                                "origin": r.origin.as_str(),
                                "state": "not-applied",
                            })
                        })
                        .collect();
                    v["registry"] = serde_json::Value::Array(registry);
                }
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            // Offline `--all`: the registry JSON array alone (control-plane
            // spec: `--all --out json` degradation).
            None => {
                let registry: Vec<serde_json::Value> = registry_rows
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "name": r.name,
                            "config_path": r.path,
                            "description": r.description,
                            "origin": r.origin.as_str(),
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::Value::Array(registry))?
                );
            }
        }
        return Ok(());
    }

    match status {
        Some(v) => {
            if all {
                print!(
                    "{}",
                    shell::render_ps_all_table(&v, &descriptions, &registry_rows)
                );
            } else {
                print!("{}", shell::render_ps_table(&v, &descriptions));
            }
        }
        None => print!("{}", shell::render_registry_listing(&registry_rows, true)),
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    Ok(())
}

/// The scaffold flags recognized inside the trailing `run --` region (after
/// the command line). A leading `--` split means clap hands the whole region
/// over as one vector, so the runtime splits command-vs-flags at the first
/// recognized flag (design D1 / app-registry spec examples).
#[derive(Debug, Default, PartialEq)]
struct AdhocFlags {
    /// The program name (`--name`; `--id` was removed and `--app` is gone
    /// already).
    name: Option<String>,
    desc: Option<String>,
    restart: Option<String>,
    restart_backoff: Option<f64>,
    envs: Vec<String>,
    workdir: Option<PathBuf>,
    /// `--force`: overwrite an existing same-name `adhoc/` record (a
    /// value-less flag).
    force: bool,
}

/// Split the trailing region into `(argv, flags)`: argv is everything up to
/// the first recognized scaffold flag; the rest is parsed as scaffold flags
/// (supporting both `--flag value` and `--flag=value`; `--force` takes no
/// value and rejects `--force=...`). The removed `--id` is recognized only to
/// refuse it with a `--name` hint — never passed through to the command
/// (unify-name-desc D1).
fn split_adhoc_trailing(
    trailing: &[String],
) -> std::result::Result<(Vec<String>, AdhocFlags), String> {
    const FLAGS: [&str; 8] = [
        "--name",
        "--id",
        "--desc",
        "--restart",
        "--restart-backoff",
        "--env",
        "--workdir",
        "--force",
    ];
    let is_flag = |t: &str| {
        FLAGS
            .iter()
            .any(|f| t == *f || t.starts_with(&format!("{f}=")))
    };
    let split = trailing
        .iter()
        .position(|t| is_flag(t))
        .unwrap_or(trailing.len());
    let (argv, rest) = trailing.split_at(split);
    let mut flags = AdhocFlags::default();
    let mut i = 0;
    while i < rest.len() {
        let tok = &rest[i];
        let (flag, inline) = match tok.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (tok.clone(), None),
        };
        let take_value = |i: &mut usize| -> std::result::Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            *i += 1;
            rest.get(*i)
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--name" => flags.name = Some(take_value(&mut i)?),
            "--id" => {
                // Consume its value (if any) so the split is stable, then
                // refuse with the migration hint instead of passing `--id` on
                // to the command line.
                let _ = take_value(&mut i);
                return Err(
                    "`--id` has been removed — use `--name <program>` to name the program".into(),
                );
            }
            "--desc" => flags.desc = Some(take_value(&mut i)?),
            "--restart" => flags.restart = Some(take_value(&mut i)?),
            "--restart-backoff" => {
                let v = take_value(&mut i)?;
                flags.restart_backoff = Some(
                    v.parse()
                        .map_err(|_| format!("--restart-backoff expects a number, got {v:?}"))?,
                );
            }
            "--env" => flags.envs.push(take_value(&mut i)?),
            "--workdir" => flags.workdir = Some(PathBuf::from(take_value(&mut i)?)),
            "--force" => {
                if inline.is_some() {
                    return Err("--force takes no value".to_string());
                }
                flags.force = true;
            }
            other => return Err(format!("unknown flag {other:?} in the run command form")),
        }
        i += 1;
    }
    Ok((argv.to_vec(), flags))
}

/// `ak run -- <cmd...>` / `run --cmd "<string>"`: daemon-first ad-hoc
/// registration (run-daemon-first). The CLI resolves the command line and
/// hands it to the daemon, which starts the program, waits for the startup
/// judgement, then lands the record. The CLI itself never writes `app_dir`.
#[allow(clippy::too_many_arguments)]
fn run_adhoc(
    config_path: &Path,
    trailing: &[String],
    cmd_str: Option<&str>,
    name: Option<&str>,
    desc: Option<&str>,
    restart: Option<&str>,
    restart_backoff: Option<f64>,
    envs: &[String],
    workdir: Option<&Path>,
    force: bool,
    json: bool,
) -> Result<()> {
    // For the `--` form the scaffold flags may ride after the command line
    // (`run -- node server.js --name worker`); split them out here.
    let (argv, flags) = if cmd_str.is_some() {
        (Vec::new(), AdhocFlags::default())
    } else {
        match split_adhoc_trailing(trailing) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("ak: error: {e}");
                std::process::exit(EXIT_CONFIG);
            }
        }
    };
    // clap-level flags (before `--`) win when set; otherwise the trailing ones.
    let name = flags.name.as_deref().or(name);
    let desc = flags.desc.as_deref().or(desc);
    let restart = flags.restart.as_deref().or(restart);
    let restart_backoff = flags.restart_backoff.or(restart_backoff);
    let workdir = flags.workdir.as_deref().or(workdir);
    // `--force` is accepted in both positions (`ak run --force -- <cmd>` and
    // `ak run -- <cmd> --force`) and has no value.
    let force = force || flags.force;
    // A run name is a program name, never a target expression: `/`, empty
    // values and the reserved `all` are exit-2 usage errors with no request
    // sent and no `app_dir` side effects (add-standalone-programs D1).
    if let Some(n) = name
        && let Err(e) = crate::supervisor::validate_standalone_name(n)
    {
        eprintln!("ak: error: {e}");
        std::process::exit(EXIT_CONFIG);
    }
    let envs: Vec<String> = if flags.envs.is_empty() {
        envs.to_vec()
    } else {
        flags.envs.clone()
    };

    let argv: Vec<String> = if let Some(s) = cmd_str {
        config::split_command(s)
    } else {
        argv
    };
    if argv.is_empty() {
        eprintln!("ak: error: no command given (use `ak run -- <cmd...>` or `--cmd \"...\"`)");
        std::process::exit(EXIT_CONFIG);
    }
    let env = match parse_envs(&envs) {
        Ok(e) => e,
        Err(code) => std::process::exit(code),
    };
    // Command resolution stays client-side: a resolution failure is exit 2 and
    // must leave `app_dir` untouched (app-registry spec).
    let (command, args) = match registry::resolve_command(&argv[0]) {
        Ok(p) => (p, argv[1..].to_vec()),
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    // The auto-naming base (D1/D8): only used for the human hint when the
    // daemon advanced the default name; the daemon derives it from the same
    // resolved command stem with the same `program` fallback.
    let auto_base = command
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "program".to_string());
    let register_only = matches!(restart, Some("no"));

    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    // daemon-first: offline is exit 3 and MUST NOT pull a daemon up.
    if let Err(e) = c.health() {
        eprintln!(
            "ak: error: {e:#} — `ak run` is daemon-first and does not start the daemon \
             for you (control endpoint: {})",
            c.endpoint().display()
        );
        std::process::exit(EXIT_UNREACHABLE);
    }
    let body = serde_json::json!({
        "name": name,
        "command": command.display().to_string(),
        "args": args,
        "env": env,
        "work_dir": workdir.map(|p| p.display().to_string()),
        "description": desc,
        "restart": restart,
        "restart_backoff": restart_backoff,
        "register_only": register_only,
        "force": force,
    });
    let mut residual: Option<serde_json::Value> = None;
    let frames = c.adhoc_run(&body, |frame| {
        if json {
            return; // --json: suppress human progress, only the final object prints
        }
        if frame.get("residual").and_then(|r| r.as_bool()) == Some(true) {
            residual = Some(frame.clone());
            return;
        }
        print_progress_frame(frame);
    });
    let mut terminal = match frames {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    };
    // Residual: prompt (or fail when non-interactive) and commit on confirm.
    if terminal.get("residual").and_then(|r| r.as_bool()) == Some(true) || residual.is_some() {
        let frame = residual.unwrap_or_else(|| terminal.clone());
        return handle_residual(&c, &frame, json);
    }
    // Auto-naming hint source (D8): the final name is in the frame; the base
    // is only needed for the human line, so it rides along here.
    if terminal.get("auto_named").and_then(|v| v.as_bool()) == Some(true)
        && let Some(obj) = terminal.as_object_mut()
    {
        obj.insert(
            "base_name".to_string(),
            serde_json::Value::String(auto_base),
        );
    }
    render_run_terminal(&terminal, json)
}

/// Print one human-readable progress frame (run-daemon-first task 6.6).
fn print_progress_frame(frame: &serde_json::Value) {
    if let Some(line) = progress_line(frame) {
        println!("{line}");
    }
}

/// The human-readable progress line for one frame, or `None` when the frame
/// carries no progress (the terminal frame). Pure so it is unit-testable.
fn progress_line(frame: &serde_json::Value) -> Option<String> {
    match frame.get("phase").and_then(|p| p.as_str()) {
        Some("staged") => {
            let est = frame
                .get("estimate_secs")
                .and_then(|e| e.as_f64())
                .unwrap_or(0.0);
            Some(format!("starting (estimated wait up to {est:.0}s)..."))
        }
        Some("waiting_startsecs") => Some("waiting for startsecs...".to_string()),
        Some("waiting_health") => {
            let est = frame
                .get("estimate_secs")
                .and_then(|e| e.as_f64())
                .unwrap_or(0.0);
            Some(format!(
                "waiting for the first health probe (up to {est:.0}s)..."
            ))
        }
        _ => None,
    }
}

/// What to do about a residual (started-but-unregistered) program.
#[derive(Debug, PartialEq, Eq)]
enum ResidualAction {
    /// Re-land the registration (user confirmed).
    Commit,
    /// Refuse: non-interactive session, or the user declined.
    Refuse(&'static str),
}

/// Decide the residual action from the session kind and the user's answer.
/// Pure (task 6.7: non-TTY defaults to refusal).
fn residual_decision(interactive: bool, answer: Option<&str>) -> ResidualAction {
    if !interactive {
        return ResidualAction::Refuse("non-interactive session defaults to refusing");
    }
    match answer.map(|a| a.trim().to_ascii_lowercase()) {
        Some(a) if a == "y" || a == "yes" => ResidualAction::Commit,
        _ => ResidualAction::Refuse("declined by the user"),
    }
}

/// Handle the residual (already started, not persisted) state (task 6.7):
/// prompt on a TTY, commit on confirm; refuse on decline or non-TTY.
fn handle_residual(c: &client::Client, frame: &serde_json::Value, json: bool) -> Result<()> {
    let program = frame
        .get("program")
        .and_then(|p| p.as_str())
        .unwrap_or("?")
        .to_string();
    let config_path = frame
        .get("config_path")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let pid = frame.get("pid").cloned().unwrap_or(serde_json::Value::Null);
    let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let answer = if interactive {
        print!(
            "program {program} is already running (pid {pid}) but not registered.\n\
             Re-land its registration at {config_path}? [y/N] "
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        Some(line)
    } else {
        None
    };
    match residual_decision(interactive, answer.as_deref()) {
        ResidualAction::Refuse(why) => {
            eprintln!(
                "ak: error: program {program} is already running (pid {pid}) but not \
                 registered (config would be {config_path}); not re-landing ({why})"
            );
            std::process::exit(EXIT_ERROR);
        }
        ResidualAction::Commit => match c.adhoc_commit(&program) {
            Ok(v) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&v)?);
                } else {
                    println!(
                        "{}",
                        v.get("result")
                            .and_then(|r| r.as_str())
                            .unwrap_or("registered")
                    );
                    println!(
                        "  config: {}",
                        v.get("config_path").and_then(|p| p.as_str()).unwrap_or("")
                    );
                    println!("  pid:    {pid}");
                }
                Ok(())
            }
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                std::process::exit(client::exit_code_of(&e));
            }
        },
    }
}

/// Render the terminal frame of an ad-hoc run (task 6.4/6.8). A partial
/// failure prints the full config for manual landing and exits non-zero.
fn render_run_terminal(frame: &serde_json::Value, json: bool) -> Result<()> {
    let (code, out, err) = run_terminal_render(frame, json);
    for line in &out {
        println!("{line}");
    }
    for line in &err {
        eprintln!("{line}");
    }
    if code != EXIT_OK {
        std::process::exit(code);
    }
    Ok(())
}

/// Pure rendering of the terminal frame into `(exit_code, stdout, stderr)`
/// (task 6.4/6.8) so the branches are unit-testable.
fn run_terminal_render(frame: &serde_json::Value, json: bool) -> (i32, Vec<String>, Vec<String>) {
    let ok = frame.get("ok").and_then(|o| o.as_bool()).unwrap_or(false);
    // `--force` + byte-identical config: nothing was written and nothing was
    // started or stopped. A fixed human hint, exit 0; `--json` carries the
    // structured object (refuse-run-existing-app D6).
    let unchanged = frame.get("unchanged").and_then(|u| u.as_bool()) == Some(true);
    // Every run product is a standalone program; a default name that was
    // already taken is advanced by the daemon (add-standalone-programs D8).
    let standalone = frame
        .get("standalone")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);
    let auto_named = frame
        .get("auto_named")
        .and_then(|a| a.as_bool())
        .unwrap_or(false);
    if json {
        // Machine-readable shape (task 6.4): name / config_path / pid / status.
        // The full frame (error, partial, config_text) rides along so a
        // script can diagnose a partial failure too. `standalone` /
        // `auto_named` are additive (D8: old scripts keep working).
        let program = frame.get("program").and_then(|p| p.as_str()).unwrap_or("");
        let config_path = frame
            .get("config_path")
            .and_then(|p| p.as_str())
            .unwrap_or("");
        let pid = frame.get("pid").cloned().unwrap_or(serde_json::Value::Null);
        let mut obj = serde_json::json!({
            "name": program,
            "config_path": config_path,
            "pid": pid,
            "standalone": standalone,
            "auto_named": auto_named,
            "status": match (ok, unchanged) {
                (_, true) => "unchanged",
                (true, false) => "started",
                (false, false) => "failed",
            },
        });
        if unchanged {
            obj["unchanged"] = serde_json::Value::Bool(true);
        }
        if !ok {
            if let Some(e) = frame.get("error") {
                obj["error"] = e.clone();
            }
            if let Some(p) = frame.get("phase") {
                obj["phase"] = p.clone();
            }
            if frame.get("partial").and_then(|p| p.as_bool()) == Some(true) {
                obj["partial"] = serde_json::Value::Bool(true);
                if let Some(t) = frame.get("config_text") {
                    obj["config_text"] = t.clone();
                }
            }
        }
        let text = serde_json::to_string_pretty(&obj).unwrap_or_default();
        let code = if ok { EXIT_OK } else { EXIT_ERROR };
        return (code, vec![text], Vec::new());
    }
    if unchanged && ok {
        return (EXIT_OK, vec![UNCHANGED_HINT.to_string()], Vec::new());
    }
    if !ok {
        let phase = frame
            .get("phase")
            .and_then(|p| p.as_str())
            .unwrap_or("startup");
        let err = frame
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("startup failed");
        let mut stderr = vec![format!("ak: error: {phase}: {err}")];
        if frame.get("partial").and_then(|p| p.as_bool()) == Some(true) {
            stderr.extend(partial_config_lines(frame));
        }
        return (EXIT_ERROR, Vec::new(), stderr);
    }
    if frame.get("partial").and_then(|p| p.as_bool()) == Some(true) {
        // Started but not persisted: report and exit non-zero with the config.
        let err = frame
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("registration not written");
        let mut stderr = vec![format!("ak: error: {err}")];
        stderr.extend(partial_config_lines(frame));
        return (EXIT_ERROR, Vec::new(), stderr);
    }
    let program = frame.get("program").and_then(|p| p.as_str()).unwrap_or("?");
    let config_path = frame
        .get("config_path")
        .and_then(|p| p.as_str())
        .unwrap_or("");
    let pid = frame
        .get("pid")
        .and_then(|p| p.as_u64())
        .map(|p| p.to_string())
        .unwrap_or_else(|| "null".to_string());
    let kind = if standalone {
        "standalone program"
    } else {
        "program"
    };
    let mut out = vec![
        format!("{kind} {program} started"),
        format!("  config: {config_path}"),
        format!("  pid:    {pid}"),
    ];
    if auto_named {
        // Design D8: name the final name and the base that was taken.
        match frame.get("base_name").and_then(|b| b.as_str()) {
            Some(base) if !base.is_empty() => {
                out.push(format!("自动命名：{program}（基名 {base} 已被占用）"));
            }
            _ => out.push(format!("自动命名：{program}")),
        }
    }
    (EXIT_OK, out, Vec::new())
}

/// The full configuration information lines of a partial failure (task 6.8).
fn partial_config_lines(frame: &serde_json::Value) -> Vec<String> {
    let program = frame.get("program").and_then(|p| p.as_str()).unwrap_or("?");
    let config_path = frame
        .get("config_path")
        .and_then(|p| p.as_str())
        .unwrap_or("");
    let mut out = vec![
        "the process is running but its registration was not written.".to_string(),
        format!("  app/program: {program}"),
        format!("  target file: {config_path}"),
    ];
    if let Some(text) = frame.get("config_text").and_then(|t| t.as_str())
        && !text.is_empty()
    {
        out.push("--- write this config by hand ---".to_string());
        out.push(text.trim_end_matches('\n').to_string());
        out.push("--- end of config ---".to_string());
    }
    out
}

/// Render argv as one paste-able line (quoting mirrors the quote-aware
/// `config::split_command` rules, so the output round-trips).
fn shell_join(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.chars().any(|c| c.is_whitespace()) {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn config_dir_of(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// After a registry change, poke a running daemon so it picks the change up
/// immediately. Offline is fine — the next `run` reads the registry anyway.
/// A reachable daemon whose reload fails is a partial failure and must not
/// exit 0: the registry changed but the daemon did not pick it up.
fn sync_if_online(config: &DaemonConfig) -> Result<()> {
    let c = client::Client::from_config(config);
    if c.health().is_ok() {
        // reload = rescan + detect only: the registry change enters pending;
        // `ak apply` makes it take effect (app-registry spec).
        c.reload().with_context(|| {
            "registry change persisted, but the running daemon failed to rescan; \
             run `ak config --reload` once the problem is fixed, then `ak apply`"
        })?;
        println!("daemon synced: registration is pending — run `ak apply` to take effect");
    }
    Ok(())
}

fn client_cmd(config_path: &Path, f: impl FnOnce(&client::Client) -> Result<()>) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    match f(&c) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Exit with the class code, but never silently — the message is
            // the only trace of what the control plane answered.
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    }
}

/// The three client forms listed by the bare-`run` usage error (design D4 /
/// control-plane spec). `run` is the ad-hoc registration verb only; starting
/// registered programs/apps is `start`.
fn run_client_forms_hint() -> &'static str {
    "ak run -- <cmd...>        register and start a new command line\n  \
     ak run --cmd \"<string>\"   the same command line as one string"
}

/// The `start|stop|restart <app> <program>` 404 hint: the name is not a
/// registered program, so the way to run an ad-hoc command line is `run --`.
fn eprint_unknown_program_hint(program: &str, e: &anyhow::Error) {
    if format!("{e:#}").contains("404") {
        eprintln!(
            "hint: `{program}` is not a registered program — to register and run \
             a new command line, use `ak run -- <cmd...>`"
        );
    }
}

/// Hint for a bare `<program>` target that only matches an app name: a single
/// token is always a program, and a whole app is `<app>/all` (D6). The CLI
/// must never fan out implicitly.
pub(crate) fn eprint_app_all_hint(program: &str, e: &anyhow::Error) {
    if format!("{e:#}").contains("404") {
        eprintln!(
            "hint: a single target is a program name; if {program:?} is an app, \
             use `{program}/all` to act on the whole app"
        );
    }
}

/// Parse the unified target grammar, exiting with the config/usage code on a
/// malformed target (add-standalone-programs D6).
fn parse_target_or_exit(first: &str, second: Option<&str>) -> Target {
    match crate::target::parse(first, second) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("ak: error: {e}");
            std::process::exit(EXIT_CONFIG);
        }
    }
}

/// `ak start|stop|restart <app> <program>`: the second positional narrows the
/// scope to one program of that app (design D1). The program must belong to
/// the app — a cross-app name is a scope error, not a silent retarget. `start`
/// blocks until the daemon's startup judgement and renders
/// `{程序名, 配置路径, PID}`; stop/restart print the daemon's result text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartVerb {
    Start,
    Stop,
    Restart,
}

fn program_scoped_cmd(
    config_path: &Path,
    expect_app: Option<&str>,
    program: &str,
    verb: StartVerb,
    json: bool,
) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    // Resolve the program's owning app first: the control-plane program
    // endpoints are name-addressed (program names are globally unique), so
    // the app scope has to be checked here (control-plane spec: 未知 app 报错).
    // A bare `<program>` target (expect_app = None) skips the ownership check
    // and may address any globally unique program name (D6).
    let info = match c.program(program) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            match expect_app {
                Some(_) => eprint_unknown_program_hint(program, &e),
                None => eprint_app_all_hint(program, &e),
            }
            std::process::exit(client::exit_code_of(&e));
        }
    };
    if let Some(app) = expect_app {
        let owner = info.get("app").and_then(|a| a.as_str()).unwrap_or("");
        if owner != app {
            eprintln!(
                "ak: error: program {program:?} does not belong to app {app:?} \
                 (its app is {owner:?})"
            );
            std::process::exit(EXIT_ERROR);
        }
    }
    match verb {
        StartVerb::Start => match c.start_and_wait(program) {
            Ok(v) => {
                render_program_result(&v, program, json);
                Ok(())
            }
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                eprint_unknown_program_hint(program, &e);
                std::process::exit(client::exit_code_of(&e));
            }
        },
        StartVerb::Stop | StartVerb::Restart => {
            let action = if verb == StartVerb::Stop {
                "stop"
            } else {
                "restart"
            };
            match c.action(program, action) {
                Ok(v) => {
                    println!(
                        "{}",
                        v.get("result").and_then(|r| r.as_str()).unwrap_or("done")
                    );
                    Ok(())
                }
                Err(e) => {
                    eprintln!("ak: error: {e:#}");
                    std::process::exit(client::exit_code_of(&e));
                }
            }
        }
    }
}

/// Render one start response as `{程序名, 配置路径, PID}` (task 6.3/6.4).
fn render_program_result(v: &serde_json::Value, name: &str, json: bool) {
    let program = v.get("name").and_then(|n| n.as_str()).unwrap_or(name);
    let config_path = v.get("config_path").and_then(|p| p.as_str()).unwrap_or("");
    let pid = v.get("pid").cloned().unwrap_or(serde_json::Value::Null);
    if json {
        let obj = serde_json::json!({
            "name": program,
            "config_path": config_path,
            "pid": pid,
            "status": "started",
        });
        println!("{obj}");
        return;
    }
    println!(
        "{}",
        program_result_line(program, config_path, &pid, "started")
    );
}

/// One human-readable `run <name>` result line. Pure (task 6.3).
fn program_result_line(
    program: &str,
    config_path: &str,
    pid: &serde_json::Value,
    status: &str,
) -> String {
    let pid_s = match pid {
        serde_json::Value::Null => "null".to_string(),
        other => other.to_string(),
    };
    format!("{program}  config={config_path}  pid={pid_s}  {status}")
}

/// `appkeeper action <program> <action>`: print the output tail and pass the
/// action's own exit code through (control-plane spec: 调用失败 1、守护不可达 3、
/// 超时 1 — anything else is the action's exit status).
fn custom_action_cmd(config_path: &Path, program: &str, action: &str) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    let v = match c.custom_action(program, action) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    };
    if let Some(out) = v
        .get("output")
        .and_then(|o| o.as_str())
        .filter(|s| !s.is_empty())
    {
        println!("{out}");
    }
    if v.get("timed_out")
        .and_then(|t| t.as_bool())
        .unwrap_or(false)
    {
        eprintln!("ak: error: action {program}.{action} timed out (process tree killed)");
        std::process::exit(EXIT_ERROR);
    }
    match v.get("exit_code").and_then(|e| e.as_i64()) {
        Some(0) | None => Ok(()),
        Some(code) => {
            eprintln!("action {program}.{action} exited with code {code}");
            std::process::exit(code.clamp(i32::MIN as i64, 255) as i32);
        }
    }
}

/// `ak remove <app>`: the daemon-executed atomic removal (guard-remove-until-
/// stopped). The CLI no longer deletes registration records or triggers a
/// reload/apply afterwards — the daemon performs the liveness guard, the
/// record deletion and the state cleanup in one turn and the result already
/// says the removal is in effect.
///
/// Exit codes follow the client contract: an unreachable daemon is 3 (via
/// [`client::exit_code_of`]), a 409 conflict / 404 unknown app is 1.
fn remove_cmd(config_path: &Path, name: &str) -> Result<()> {
    // Unified target grammar (add-standalone-programs D6): a bare name is a
    // standalone program, `<app>/all` a whole app. An app-internal program
    // cannot be removed on its own — edit the compose declaration instead.
    let target = parse_target_or_exit(name, None);
    let (is_standalone, name) = match target {
        Target::Program(p) => (true, p),
        Target::AppAll(a) => (false, a),
        Target::AppProgram { .. } => {
            eprintln!(
                "ak: error: a program of an app cannot be removed on its own; \
                 edit the compose declaration and run `ak apply`, or remove the \
                 whole app with `<app>/all`"
            );
            std::process::exit(EXIT_CONFIG);
        }
    };
    client_cmd(config_path, |c| {
        let result = if is_standalone {
            c.remove_program(&name)
        } else {
            c.remove_app(&name)
        };
        match result {
            Ok(v) => {
                println!(
                    "{}",
                    v.get("result")
                        .and_then(|r| r.as_str())
                        .unwrap_or("removed")
                );
                Ok(())
            }
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                // A single token is a program name; if it only names an app,
                // the fix is `<app>/all` (D6).
                if is_standalone {
                    eprint_app_all_hint(&name, &e);
                }
                std::process::exit(client::exit_code_of(&e));
            }
        }
    })
}

/// `ak webui` (add-webui-launch-command, webui-open-best-effort): daemon-first
/// — read the console's runtime status from `GET /v1/webui`, then print/open
/// according to the mode. Offline is the client contract's exit 3.
///
/// Once the daemon reports `enabled && serving`, the URL is the command's
/// deliverable: it is printed and flushed *before* the reachability probe and
/// the browser launch, so neither can delay or suppress it. Exit 1 is reserved
/// for the daemon's own verdict (not enabled / not serving); headless, probe
/// failure and launch failure only add one `ak: warning:` line on stderr and
/// exit 0.
fn webui_cmd(config_path: &Path, print_url: bool, json: bool) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    let status = match c.webui() {
        Ok(status) => status,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    };
    let mode = if print_url {
        webui_open::WebuiMode::PrintUrl
    } else if json {
        webui_open::WebuiMode::Json
    } else {
        webui_open::WebuiMode::Open
    };
    let route = webui_open::current_route();
    match webui_open::plan(&status, mode, route.gui()) {
        webui_open::Plan::Unavailable { reason } => {
            eprintln!("ak: error: {reason}");
            std::process::exit(EXIT_ERROR);
        }
        webui_open::Plan::Print { line } => println!("{line}"),
        webui_open::Plan::Open { url, .. } => {
            println!("{url}");
            // `/api/health` is public: the probe uses the base URL, so the
            // bootstrap token never travels in a request line.
            use std::io::Write as _;
            std::io::stdout().flush()?;
            let (code, notes) = webui_open::execute(
                &route,
                || webui_open::wait_ready(&status.url, webui_open::HEALTH_BUDGET),
                || webui_open::launch_routed(&route, &url),
            );
            for note in &notes {
                eprintln!("{note}");
            }
            if code != EXIT_OK {
                std::process::exit(code);
            }
        }
    }
    Ok(())
}

/// `ak start|stop|restart <app>`: app-level fan-out; the server expands it in
/// the established order and reports per-program results. For `start` the
/// per-program `{name, config_path, pid, status}` is rendered and any failure
/// exits non-zero (run-daemon-first 6.3).
fn fanout_cmd(config_path: &Path, app: &str, verb: &str, json: bool) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    let v = match if verb == "start" {
        c.app_start_and_wait(app)
    } else {
        c.app_action(app, verb)
    } {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    };
    if verb == "start" {
        return render_fanout_start(&v, json);
    }
    println!(
        "{}",
        v.get("result").and_then(|r| r.as_str()).unwrap_or("done")
    );
    Ok(())
}

/// Render a `start <app>` fan-out: one line per program
/// `{程序名, 配置路径, PID, 状态}`; all-success exits 0, any failure lists the
/// failures and exits non-zero (task 6.3/6.4).
fn render_fanout_start(v: &serde_json::Value, json: bool) -> Result<()> {
    let (code, out, err) = fanout_start_render(v, json);
    for line in &out {
        println!("{line}");
    }
    for line in &err {
        eprintln!("{line}");
    }
    if code != EXIT_OK {
        std::process::exit(code);
    }
    Ok(())
}

/// Pure rendering of a `start <app>` fan-out into `(exit_code, stdout, stderr)`
/// (task 6.3/6.4).
fn fanout_start_render(v: &serde_json::Value, json: bool) -> (i32, Vec<String>, Vec<String>) {
    let programs = v
        .get("programs")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    let mut failed = Vec::new();
    let mut entries = Vec::new();
    for p in &programs {
        let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("?");
        let config_path = p.get("config_path").and_then(|c| c.as_str()).unwrap_or("");
        let pid = p.get("pid").cloned().unwrap_or(serde_json::Value::Null);
        let result = p.get("result").and_then(|r| r.as_str()).unwrap_or("");
        let ok = !result.starts_with("error");
        if !ok {
            failed.push(format!("{name}: {result}"));
        }
        entries.push(serde_json::json!({
            "name": name,
            "config_path": config_path,
            "pid": pid,
            "status": if ok { "started" } else { "failed" },
            "result": result,
        }));
    }
    let code = if failed.is_empty() {
        EXIT_OK
    } else {
        EXIT_ERROR
    };
    if json {
        let text = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into());
        return (code, vec![text], Vec::new());
    }
    let mut out = Vec::new();
    for e in &entries {
        let name = e.get("name").and_then(|n| n.as_str()).unwrap_or("?");
        let config_path = e.get("config_path").and_then(|c| c.as_str()).unwrap_or("");
        let pid = e.get("pid").cloned().unwrap_or(serde_json::Value::Null);
        let status = e.get("status").and_then(|s| s.as_str()).unwrap_or("");
        let result = e.get("result").and_then(|x| x.as_str()).unwrap_or("");
        out.push(format!(
            "{} ({result})",
            program_result_line(name, config_path, &pid, status)
        ));
    }
    let mut err = Vec::new();
    if !failed.is_empty() {
        err.push(format!(
            "ak: error: {} program(s) failed to start:",
            failed.len()
        ));
        for f in &failed {
            err.push(format!("  {f}"));
        }
    }
    (code, out, err)
}

// -- add --apply --------------------------------------------------------------

/// Outcome of `add --apply` / the run ad-hoc form: the caller prints
/// `Applied`/the message and terminates with the outcome's exit code (0 for
/// `Applied`). Kept free of `process::exit` so tests can drive the branches.
#[derive(Debug)]
enum AddApplyOutcome {
    /// The control-plane result text (rendered apply result).
    Applied(String),
    /// The daemon answered but the apply failed: message + exit code.
    Failed(String, i32),
}

/// Apply one app right after registering (app scope only — other apps'
/// pending is untouched). When the daemon is offline it is pulled up in the
/// background first (background-daemon spec), so the "take effect now"
/// entries never fail with "daemon offline".
fn apply_after_add(config: &DaemonConfig, config_path: &Path, app: &str) -> AddApplyOutcome {
    let config_dir = config_dir_of(config_path);
    match daemonize::ensure_daemon(config, config_path, &config_dir) {
        daemonize::SpawnOutcome::Ready { .. } => {}
        daemonize::SpawnOutcome::TimedOut { log_path } => {
            return AddApplyOutcome::Failed(
                format!(
                    "the daemon did not become ready, so app[{app}] could not take effect; \
                     see {} (check the config with `ak validate`)",
                    log_path.display()
                ),
                EXIT_ERROR,
            );
        }
    }
    let c = client::Client::from_config(config);
    match c.apply(Some(app), None, false) {
        Ok(v) => AddApplyOutcome::Applied(
            v.get("result")
                .and_then(|r| r.as_str())
                .unwrap_or("applied")
                .to_string(),
        ),
        Err(e) => AddApplyOutcome::Failed(format!("{e:#}"), client::exit_code_of(&e)),
    }
}

// -- `ak dev` (add-foreground-run, add-dev-webui) -----------------------------

/// `ak dev [dir] [-f FILE] [-e K=V] [-v] [--no-webui] [--no-open]`: run the
/// declaration in this terminal as the current user, with no daemon contact
/// and no log files unless `log.file = true` (design D1-D10). All preflight failures are
/// config-class errors (exit 2) before any process is started; the shared
/// supervisor engine then drives the run and this host maps its outcome to
/// the exit code.
fn dev_cmd(
    explicit_config: Option<&Path>,
    dir: &Path,
    file: Option<&Path>,
    envs: &[String],
    verbose: u8,
    no_webui: bool,
    no_open: bool,
) -> Result<()> {
    // Root/elevation refusal happens BEFORE the declaration is read (D4): a
    // sudo/root invocation must not even open project files to decide.
    if foreground::session_elevated() {
        eprintln!(
            "ak: error: `ak dev` runs as the current user and refuses elevation (euid 0 / an \
             elevated token); drop sudo and retry"
        );
        std::process::exit(EXIT_CONFIG);
    }
    // `-v` only sets a default filter: a set `RUST_LOG` always wins. The
    // filter is never written back to the process environment, so the child
    // cannot inherit it (design D2).
    if verbose > 0 || std::env::var_os("RUST_LOG").is_some() {
        let level = if verbose >= 2 { "debug" } else { "info" };
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level))
            .try_init()
            .ok();
    }
    // `-e NAME=VALUE` pairs are validated before any path work; they are
    // merged over the built-in declaration variables once `base_dir` is known.
    let env_vars = match parse_envs(envs) {
        Ok(v) => v,
        Err(code) => std::process::exit(code),
    };
    let decl = match declaration_path(Some(dir), file, "ak dev") {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("ak: error: {msg}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    let content = match std::fs::read_to_string(&decl) {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "ak: error: cannot read the declaration {}: {e}",
                decl.display()
            );
            std::process::exit(EXIT_CONFIG);
        }
    };
    let base_dir = match compose_up_base_dir(&decl) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("ak: error: {msg}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    // Built-in defaults first, then `-e` (explicit values win) — the same
    // order `compose up` uses, so both entries render identically.
    let mut vars = config::declaration_builtin_vars(&base_dir);
    vars.extend(env_vars);
    // The declared `[app] name` (else the directory name) labels the render;
    // it is never compared with the directory name (D8).
    let name = match config::dev_entry_name(declared_name(&content).as_deref(), &base_dir) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    // Only an explicit `-c` contributes, and only its `[app-default]` table
    // (D2). No daemon config is read or required otherwise.
    let defaults = match config::load_foreground_defaults(explicit_config) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    let caller_path = std::env::var_os("PATH");
    let run = match config::resolve_declaration_for_run(
        &content,
        &base_dir,
        &name,
        caller_path.as_deref(),
        &vars,
        defaults.as_ref(),
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    // Non-root identity rules (process-management): a cross-uid `user` or a
    // group the caller does not belong to is refused before spawn.
    if let Err(e) = config::check_identity_feasible(&run.app) {
        eprintln!("ak: error: {e:#}");
        std::process::exit(EXIT_CONFIG);
    }
    // Single-program terminal shape: put `ak dev`'s own terminal into
    // non-canonical, no-echo mode (ISIG kept so Ctrl+C still reaches `ak dev`
    // and is forwarded to the program group). Restored on every exit path.
    let single_terminal = run.app.programs.len() == 1 && crate::platform::stdio_is_tty();
    let mut raw_terminal = if single_terminal {
        match crate::platform::RawTerminalGuard::enter_keep_isig() {
            Ok(guard) => guard,
            Err(e) => {
                eprintln!("ak: warning: cannot switch the terminal to raw mode: {e}");
                None
            }
        }
    } else {
        None
    };
    if run.ignores_actions {
        // Actions are supported in this mode — through the dev console, whose
        // `POST /api/programs/{name}/actions/{action}` runs them on the daemon
        // path. `ak dev` itself executes none, so the note says where they run
        // instead of claiming they never do; `--no-webui` removes that entry
        // point, which is then worth stating.
        if no_webui {
            eprintln!(
                "ak: note: custom actions are not run by `ak dev` (`--no-webui` disables the dev \
                 console, their only entry point)"
            );
        } else {
            eprintln!(
                "ak: note: custom actions run from the dev web console, not from `ak dev` itself"
            );
        }
    }

    // The engine runs in-process with the dev host policy: no
    // state_dir/state.json, no registry scans, always pull up, and ends when
    // the programs do (add-dev-webui D2). The daemon `log_dir` is untouched;
    // program files are written only when `log.file = true` (under the
    // declaration dir's `.appkeeper/logs/`). Only the declaration's declared
    // paths reach the projections; `-c` contributed its `[app-default]`
    // during resolution, never the daemon-only keys.
    let sup = Supervisor::new_for(Host::Dev, DaemonConfig::default(), &base_dir)
        .context("failed to create the dev supervisor")?;
    if single_terminal {
        foreground::install_winch_forwarding(&sup)?;
    }
    // The attachment shape is fixed by the host (single vs multi) and, for a
    // single program, by whether `ak dev` itself is on a terminal: pty when
    // stdin+stdout are both TTYs, pipe otherwise. `--no-webui` only turns the
    // console off and never changes the shape.
    sup.bootstrap_resolved(run.app)?;
    // Health probes feed the same `record_health` + `Command::HealthRestart`
    // path as the daemon (no separate dev health loop).
    supervisor::spawn_health_checker(Arc::clone(&sup))?;
    // Terminal lifecycle lines: a read-only renderer diffing the shared state
    // every 50ms (design D5). Its first pass runs here, after the bootstrap
    // spawns and before `run` starts ticking.
    let renderer = foreground::Renderer::spawn(Arc::clone(&sup));
    // The embedded console: system-assigned loopback port, fresh per-run
    // token, same router/projections/actions as the daemon (design D6).
    // `--no-webui` only disables the console; failures only warn.
    let console = if no_webui {
        None
    } else {
        foreground::DevConsole::start(&sup, !no_open)
    };
    // Stop signals: record the signal (exit 130) and ask the engine to
    // shut down through the shared command/state path.
    let signalled = Arc::new(AtomicBool::new(false));
    foreground::install_stop_signals(Arc::clone(&signalled), &sup)?;
    // The engine owns lifecycle, dependencies, health and stopping; the host
    // only maps the returned fact to an exit code (design D4).
    let outcome = sup.run();
    renderer.finish();
    if let Some(console) = console {
        console.stop_and_join();
    }
    let code = {
        let st = sup.state.lock().unwrap();
        let single = st.programs.len() == 1;
        foreground::exit_code(outcome, signalled.load(Ordering::SeqCst), &st, single)
    };
    if let Some(guard) = &mut raw_terminal {
        guard.restore();
    }
    if code != EXIT_OK {
        std::process::exit(code);
    }
    Ok(())
}

// -- compose up (add-compose-up) ----------------------------------------------

/// `ak compose up [dir]`: declarative one-command bring-up (add-compose-up
/// D6). The CLI reads the declaration, asks the daemon for the
/// zero-side-effect preview, resolves the same-name branch (TTY confirmation
/// for needs-update/adhoc-takeover) and streams the execution frames. With
/// the daemon offline it is pulled up in the background first
/// (`daemonize::ensure_daemon` — the `compose --apply` family behavior).
fn compose_up_cmd(
    config_path: &Path,
    dir: Option<&Path>,
    file: Option<&Path>,
    name: Option<&str>,
    force: bool,
    envs: &[String],
    json: bool,
) -> Result<()> {
    // `-e NAME=VALUE` pairs feed `${NAME}` in the declaration; malformed pairs
    // are config errors (same rule as `ak run --env`), checked before any
    // daemon contact or path work. The built-in variables are merged after
    // `base_dir` is known (below).
    let env_vars = match parse_envs(envs) {
        Ok(v) => v,
        Err(code) => std::process::exit(code),
    };
    // 1. Client-side resolution: declaration file, base dir, app name. All
    //    failures here are config-class errors with zero side effects and no
    //    daemon contact (app-registry spec: 找不到声明文件 / 保留字与非法名).
    let decl = match compose_up_declaration_path(dir, file) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("ak: error: {msg}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    let content = std::fs::read_to_string(&decl)
        .with_context(|| format!("cannot read the declaration {}", decl.display()))?;
    let base_dir = match compose_up_base_dir(&decl) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("ak: error: {msg}");
            std::process::exit(EXIT_CONFIG);
        }
    };
    // Built-in `CURDIR` / `PWD` / `USER` defaults first, then `-e` (explicit
    // values win). Computed here: the daemon renders, but `PWD` / `USER`
    // describe the caller (design D1/D2). The existing `vars` field carries
    // them — no protocol change.
    let mut vars = config::declaration_builtin_vars(&base_dir);
    vars.extend(env_vars);
    let app = match compose_up_app_name(&base_dir, name, declared_name(&content)) {
        Ok(n) => n,
        Err(msg) => {
            eprintln!("ak: error: {msg}");
            std::process::exit(EXIT_CONFIG);
        }
    };

    // 2. Daemon-first with the implicit background pull-up (app-registry
    //    spec: 守护离线隐式拉起 — never an offline error, never offline
    //    direct writes).
    let config = client::load_config(config_path)?;
    let config_dir = config_dir_of(config_path);
    match daemonize::ensure_daemon(&config, config_path, &config_dir) {
        daemonize::SpawnOutcome::Ready { already_online } => {
            if !already_online && !json {
                println!("daemon started in the background");
            }
        }
        daemonize::SpawnOutcome::TimedOut { log_path } => {
            eprintln!(
                "ak: error: the daemon did not become ready, so app[{app}] could not be \
                 brought up; see {} (check the config with `ak validate`)",
                log_path.display()
            );
            std::process::exit(EXIT_ERROR);
        }
    }

    // 3. Preview (zero side effects): the daemon renders + classifies.
    let c = client::Client::from_config(&config);
    let pv = match c.compose_up_preview(&compose_up_body(&app, &content, &base_dir, false, &vars)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            std::process::exit(client::exit_code_of(&e));
        }
    };
    let class = pv
        .get("classification")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !json {
        print_up_preview(&app, &pv);
    }
    // Non-fatal identity notices (e.g. "runs as root") go to stderr so a
    // `--json` stdout stream stays machine-clean; they never change the code.
    if let Some(warnings) = pv.get("warnings").and_then(|v| v.as_array()) {
        for warning in warnings.iter().filter_map(|w| w.as_str()) {
            eprintln!("ak: warning: {warning}");
        }
    }

    // 4. The same-name branch: TTY confirmation for needs-update /
    //    adhoc-takeover, refusal for external-refused (with or without
    //    --force), direct submission otherwise.
    let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let needs_confirmation = matches!(class.as_str(), "needs-update" | "adhoc-takeover");
    let answer = if needs_confirmation && interactive && !force {
        // The prompt rides stderr so a piped/captured stdout stays clean.
        eprint!("{}", compose_up_prompt(&app, &class));
        use std::io::Write;
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        Some(line)
    } else {
        None
    };
    let submit_force = match compose_up_decision(&class, force, interactive, answer.as_deref()) {
        UpDecision::Submit(f) => f,
        UpDecision::Decline => {
            eprintln!(
                "ak: error: nothing was changed — the existing record and its programs \
                 are untouched"
            );
            std::process::exit(EXIT_ERROR);
        }
        UpDecision::RefuseNoTty => {
            eprintln!(
                "ak: error: app {app:?} needs a confirmation ({class}) but this session \
                 is not interactive — re-run with --force to skip the prompt"
            );
            std::process::exit(EXIT_ERROR);
        }
        UpDecision::RefuseExternal => {
            let hint = pv.get("hint").and_then(|h| h.as_str()).unwrap_or("");
            eprintln!("ak: error: {hint}");
            std::process::exit(EXIT_ERROR);
        }
    };

    // 5. Submit and stream. A non-2xx answer (a race moved the classification
    //    between preview and submit, or staging failed) is an api error.
    let mut terminal = serde_json::Value::Null;
    let frames = c.compose_up(
        &compose_up_body(&app, &content, &base_dir, submit_force, &vars),
        |frame| {
            if json {
                // --json 直通帧流: every frame passes through as one JSON line.
                if let Ok(line) = serde_json::to_string(frame) {
                    println!("{line}");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                }
            } else {
                print_up_frame(frame);
            }
            terminal = frame.clone();
        },
    );
    if let Err(e) = frames {
        eprintln!("ak: error: {e:#}");
        std::process::exit(client::exit_code_of(&e));
    }
    let (code, out, err) = up_terminal_render(&terminal, json);
    for line in out {
        println!("{line}");
    }
    for line in err {
        eprintln!("{line}");
    }
    if code != EXIT_OK {
        std::process::exit(code);
    }
    Ok(())
}

/// The `/v1/compose/up(/preview)` request body: the declaration CONTENT, the
/// base directory, the caller's PATH and the `-e/--env` variable values —
/// never a file path (control-plane spec: TCP 形态下 CLI 与守护进程可不在同一
/// 台机器).
fn compose_up_body(
    app: &str,
    content: &str,
    base_dir: &Path,
    force: bool,
    vars: &std::collections::BTreeMap<String, String>,
) -> serde_json::Value {
    serde_json::json!({
        "name": app,
        "content": content,
        "base_dir": base_dir.display().to_string(),
        "caller_path": std::env::var_os("PATH").map(|p| p.to_string_lossy().into_owned()),
        "force": force,
        "vars": vars,
    })
}

/// The declaration file `compose up` reads: `-f` wins (the name is
/// unrestricted); otherwise the ONLY candidate is `<dir>/appkeeper.toml` —
/// no upward recursion (add-compose-up spec). The error names the searched
/// location(s).
fn compose_up_declaration_path(
    dir: Option<&Path>,
    file: Option<&Path>,
) -> std::result::Result<PathBuf, String> {
    declaration_path(dir, file, "compose up")
}

/// The verb-aware discovery rule shared by `compose up` and `ak dev`: only
/// the verb in the diagnostic changes.
fn declaration_path(
    dir: Option<&Path>,
    file: Option<&Path>,
    verb: &str,
) -> std::result::Result<PathBuf, String> {
    if let Some(f) = file {
        if f.is_file() {
            return Ok(f.to_path_buf());
        }
        return Err(format!(
            "declaration file {} not found (`-f` names the file exactly, no search)",
            f.display()
        ));
    }
    let dir = dir.unwrap_or(Path::new("."));
    let candidate = dir.join(config::DECLARATION_FILE);
    if candidate.is_file() {
        return Ok(candidate);
    }
    if !dir.is_dir() {
        return Err(format!(
            "{} is not a directory (looked for {}); pass `-f <file>` to name the \
             declaration explicitly",
            dir.display(),
            candidate.display()
        ));
    }
    Err(format!(
        "no declaration at {} ({verb} does not search parent directories); pass \
         `-f <file>` to name the declaration explicitly",
        candidate.display()
    ))
}

/// The rendering base directory: the declaration file's directory,
/// canonicalized so relative `work_dir`s land as absolute paths.
fn compose_up_base_dir(decl: &Path) -> std::result::Result<PathBuf, String> {
    // A relative `-f single.toml` has an empty parent; resolve it against the
    // current directory instead of trying to canonicalize "".
    let dir = decl
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::canonicalize(dir).map_err(|e| {
        format!(
            "cannot resolve the declaration directory {}: {e}",
            dir.display()
        )
    })
}

/// The declaration's `[app] name`, if the declaration parses. A parse failure
/// is treated as "undeclared" here: the daemon reports the real parse error at
/// the preview stage (design D3).
fn declared_name(content: &str) -> Option<String> {
    toml::from_str::<config::AppRaw>(content)
        .ok()
        .and_then(|raw| raw.app.and_then(|m| m.name))
}

/// The compose-up app name (design D3): `--name` wins, else the declared
/// `[app] name`, else the declaration directory's name. The shared cascade
/// rejects a declared/explicit mismatch before any daemon contact; the final
/// name must pass the naming rules and never be the reserved `all`.
fn compose_up_app_name(
    base_dir: &Path,
    override_name: Option<&str>,
    declared: Option<String>,
) -> std::result::Result<String, String> {
    let fallback = base_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());
    let name = registry::app_name(override_name, declared.as_deref(), &fallback)
        .map_err(|e| format!("{e:#}"))?;
    if config::RESERVED_APP_NAMES.contains(&name.as_str()) {
        return Err(format!(
            "app name {name:?} is reserved: `ak apply all` means apply-all; choose another --name"
        ));
    }
    if !config::is_valid_name(&name) {
        return Err(format!(
            "app name {name:?} is invalid: {} (pass --name to choose one)",
            config::NAME_RULE
        ));
    }
    Ok(name)
}

/// What `compose up` does after the preview (add-compose-up D6 / app-registry
/// spec). Pure over the classification, the flags and the session kind so
/// every branch is unit-testable (tasks 4.2/4.3).
#[derive(Debug, PartialEq, Eq)]
enum UpDecision {
    /// Submit with this force flag (fresh/identical ride the caller's flag;
    /// the daemon ignores it for those classes).
    Submit(bool),
    /// The user answered no on the TTY: zero changes, non-zero exit.
    Decline,
    /// Confirmation needed but stdin is not a TTY: zero side effects, non-zero
    /// exit; `--force` is the documented bypass.
    RefuseNoTty,
    /// An external deployment record: never overwritten, even with --force.
    RefuseExternal,
}

/// The post-preview decision (app-registry spec): external-refused refuses
/// outright; needs-update/adhoc-takeover need `--force` or an interactive
/// yes; a decline and a non-TTY session both refuse with zero side effects;
/// fresh/identical submit directly.
fn compose_up_decision(
    class: &str,
    force: bool,
    interactive: bool,
    answer: Option<&str>,
) -> UpDecision {
    match class {
        "external-refused" => UpDecision::RefuseExternal,
        "needs-update" | "adhoc-takeover" => {
            if force {
                // `--force` is the passthrough form of answering yes.
                return UpDecision::Submit(true);
            }
            if !interactive {
                return UpDecision::RefuseNoTty;
            }
            match answer.map(|a| a.trim().to_ascii_lowercase()) {
                Some(a) if a == "y" || a == "yes" => UpDecision::Submit(true),
                _ => UpDecision::Decline,
            }
        }
        _ => UpDecision::Submit(force),
    }
}

/// The TTY confirmation prompt (add-compose-up D6): the takeover branch says
/// what adoption means.
fn compose_up_prompt(app: &str, class: &str) -> String {
    if class == "adhoc-takeover" {
        format!(
            "app {app:?} is a run (ad-hoc) record — adopt it as a compose record \
             (stop, rewrite, restart)? [y/N] "
        )
    } else {
        format!(
            "app {app:?} already exists with a different configuration — overwrite it \
             (stop, rewrite, restart)? [y/N] "
        )
    }
}

/// The human preview summary printed before the submission (add-compose-up
/// D3: the CLI renders the classification details the daemon attached).
fn print_up_preview(app: &str, pv: &serde_json::Value) {
    let class = pv
        .get("classification")
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let record = pv.get("record_path").and_then(|v| v.as_str()).unwrap_or("");
    match class {
        "fresh" => println!("app[{app}] is new — registering via the daemon"),
        "identical" => {
            println!("declaration matches app[{app}] ({record}) — converging programs");
        }
        "needs-update" | "adhoc-takeover" => {
            let what = if class == "adhoc-takeover" {
                "is an ad-hoc run record"
            } else {
                "differs from the declaration"
            };
            println!("app[{app}] {what} (record {record}):");
            if let Some(diff) = pv.get("diff").and_then(|d| d.as_array()) {
                for d in diff {
                    if let Some(text) = d.as_str() {
                        println!("  changed: {text}");
                    }
                }
            }
            print_up_program_states(pv);
        }
        "external-refused" => {
            // The refusal message carries the daemon's hint.
        }
        _ => {}
    }
}

/// The existing programs' states as the preview reports them.
fn print_up_program_states(pv: &serde_json::Value) {
    if let Some(programs) = pv.get("programs").and_then(|p| p.as_array()) {
        for p in programs {
            let name = p.get("program").and_then(|v| v.as_str()).unwrap_or("?");
            let state = p.get("state").and_then(|v| v.as_str()).unwrap_or("?");
            let stopped = p
                .get("user_stopped")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            println!(
                "  program {name} is {state}{}",
                if stopped { " (user stopped)" } else { "" }
            );
        }
    }
}

/// One human-readable progress frame of the compose-up stream (add-compose-up
/// task 4.2: 进度逐行打印).
fn print_up_frame(frame: &serde_json::Value) {
    match frame.get("phase").and_then(|p| p.as_str()) {
        Some("staged") | Some("ensuring") => {
            if let Some(line) = progress_line(frame) {
                println!("{line}");
            } else {
                println!("ensuring the declared programs are running...");
            }
        }
        Some("starting") => {
            let program = frame.get("program").and_then(|p| p.as_str()).unwrap_or("?");
            println!("starting {program}...");
        }
        Some("started") => {
            let program = frame.get("program").and_then(|p| p.as_str()).unwrap_or("?");
            let pid = frame.get("pid").cloned().unwrap_or(serde_json::Value::Null);
            println!("started {program} (pid {pid})");
        }
        _ => {}
    }
}

/// Pure rendering of the compose-up terminal frame into `(exit_code, stdout,
/// stderr)` (add-compose-up tasks 4.2/4.3). In `--json` mode the frame stream
/// already passed through, so only the exit code comes back. Skipped programs
/// (restart=no / user stop records) surface as notes in both branches.
fn up_terminal_render(frame: &serde_json::Value, json: bool) -> (i32, Vec<String>, Vec<String>) {
    let ok = frame.get("ok").and_then(|o| o.as_bool()).unwrap_or(false);
    if json {
        return (
            if ok { EXIT_OK } else { EXIT_ERROR },
            Vec::new(),
            Vec::new(),
        );
    }
    if !ok {
        let phase = frame
            .get("phase")
            .and_then(|p| p.as_str())
            .unwrap_or("startup");
        let program = frame.get("program").and_then(|p| p.as_str());
        let reason = frame
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("compose up failed");
        let scope = program.map(|p| format!(" ({p})")).unwrap_or_default();
        return (
            EXIT_ERROR,
            Vec::new(),
            vec![format!("ak: error: {phase}{scope}: {reason}")],
        );
    }
    let app = frame.get("app").and_then(|a| a.as_str()).unwrap_or("?");
    let config_path = frame
        .get("config_path")
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let unchanged = frame.get("unchanged").and_then(|u| u.as_bool()) == Some(true);
    let identical = frame.get("identical").and_then(|u| u.as_bool()) == Some(true);
    let mut out = Vec::new();
    if unchanged {
        out.push(format!(
            "app[{app}] unchanged: the declaration matches the record and every program \
             is running"
        ));
    } else if identical {
        out.push(format!(
            "app[{app}] converged: the record was untouched, missing programs were pulled up"
        ));
    } else {
        out.push(format!("app[{app}] registered"));
        out.push(format!("  config: {config_path}"));
    }
    if let Some(programs) = frame.get("programs").and_then(|p| p.as_array()) {
        for p in programs {
            let name = p.get("program").and_then(|v| v.as_str()).unwrap_or("?");
            let pid = p.get("pid").cloned().unwrap_or(serde_json::Value::Null);
            out.push(format!("  started {name} (pid {pid})"));
        }
    }
    if let Some(skipped) = frame.get("skipped").and_then(|p| p.as_array()) {
        for s in skipped {
            let name = s.get("program").and_then(|v| v.as_str()).unwrap_or("?");
            let reason = s.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            out.push(format!("  note: {name} skipped: {reason}"));
        }
    }
    (EXIT_OK, out, Vec::new())
}

// -- validate ---------------------------------------------------------------

/// Print identity notices for `app` without failing (add-program-user D3):
/// `ak validate` runs as the caller, so it cannot judge whether the *daemon*
/// can switch identities — that gate lives in the daemon. Locally we only
/// surface what is certainly worth knowing (root execution, and why the
/// daemon would refuse this declaration).
fn print_identity_warnings(app: &config::ResolvedApp) {
    match config::check_identity_feasible(app) {
        Ok(warnings) => {
            for warning in warnings {
                eprintln!("ak: warning: {warning}");
            }
        }
        Err(e) => eprintln!("ak: warning: {e:#}"),
    }
}

fn validate(config_path: &Path, single: Option<&Path>) -> Result<()> {
    if let Some(p) = single {
        let config = client::load_config(config_path)?;
        let (raw, _) = config::AppRaw::load(p)?;
        let name = registry::name_from_dir(p);
        let app = config::resolve_app(&name, p, &raw, config.app_default.as_ref())?;
        config::validate_all(&[app.clone()])?;
        print_identity_warnings(&app);
        println!(
            "OK: app {:?} with {} program(s)",
            app.name,
            app.programs.len()
        );
        for prog in &app.programs {
            println!("  - {} <{}>", prog.name, prog.command);
        }
        return Ok(());
    }
    let (config, existed) = DaemonConfig::load_or_default(config_path)?;
    if !existed {
        println!(
            "OK: no daemon config at {} (built-in defaults in effect)",
            config_path.display()
        );
    }
    let config_dir = config_dir_of(config_path);
    let apps = registry::ListedApp::good(registry::list(&config, &config_dir)?);
    let mut resolved = Vec::new();
    for l in &apps {
        // Position decides the record kind: `adhoc/` records are standalone
        // programs, validated as such (never as apps).
        resolved.push(registry::resolve_listed(&config, l)?);
    }
    config::validate_all(&resolved)?;
    for app in &resolved {
        print_identity_warnings(app);
    }
    println!(
        "OK: daemon config + {} registered app(s), {} program(s)",
        resolved.len(),
        resolved.iter().map(|a| a.programs.len()).sum::<usize>()
    );
    for a in &resolved {
        println!("  app {:?} ({})", a.name, a.path.display());
        for p in &a.programs {
            println!("    - {} <{}>", p.name, p.command);
        }
    }
    Ok(())
}

// -- config subcommand ------------------------------------------------------

/// One short health probe after a config write (design D6): online → a reload
/// hint, offline/failure → an offline note. Never retries, never blocks and
/// never fails the action; the probe address comes from the pre-modification
/// config (a running daemon still listens on the old values). `None` when the
/// same command carries `--reload` (the reload follows immediately).
fn config_sync_hint(config: &DaemonConfig, reload_attached: bool) -> Option<&'static str> {
    if reload_attached {
        return None;
    }
    let c = client::Client::from_config(config);
    if c.health().is_ok() {
        Some(
            "note: daemon is online — run `ak config --reload` (then `ak apply` if apps \
             changed) for the new config to take effect",
        )
    } else {
        Some("note: daemon is offline — the change takes effect at next start")
    }
}

/// `ak config [--reload]`: run the local action class first (clap enforces the
/// mutual exclusion and rejects `--reload` with `--get`/`--init`), then, when
/// `--reload` was given, ask the daemon to re-read the config and rescan
/// (design D3). `--reload` alone skips the local action entirely. Any failing
/// step returns its own exit code so tests can drive the branches.
fn config_cmd(
    config_path: &Path,
    sets: &[String],
    gets: &[String],
    deletes: &[String],
    edit: bool,
    init: bool,
    reload: bool,
) -> Result<i32> {
    let local_action = !sets.is_empty() || !gets.is_empty() || !deletes.is_empty() || edit || init;
    if local_action {
        let code = config_local_cmd(config_path, sets, gets, deletes, edit, init, reload)?;
        if code != EXIT_OK {
            return Ok(code);
        }
    }
    if reload {
        return reload_cmd(config_path);
    }
    Ok(EXIT_OK)
}

/// The daemon reload half of `ak config --reload`: `POST /v1/reload`, print
/// the daemon's pending preview, map a failed answer to its exit class
/// (offline = 3, per the control-plane contract).
fn reload_cmd(config_path: &Path) -> Result<i32> {
    let config = client::load_config(config_path)?;
    let c = client::Client::from_config(&config);
    match c.reload() {
        Ok(v) => {
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("reloaded")
            );
            Ok(EXIT_OK)
        }
        Err(e) => {
            eprintln!("ak: error: {e:#}");
            Ok(client::exit_code_of(&e))
        }
    }
}

/// `ak config` local half: perform exactly one action class (clap enforces
/// the mutual exclusion). Returns the process exit code so tests can drive
/// the branches; config-level problems print to stderr and return
/// `EXIT_CONFIG` (2), IO errors bubble up (`EXIT_ERROR` via main).
/// `reload_attached` suppresses the "run `ak config --reload`" hint — the
/// reload follows immediately.
fn config_local_cmd(
    config_path: &Path,
    sets: &[String],
    gets: &[String],
    deletes: &[String],
    edit: bool,
    init: bool,
    reload_attached: bool,
) -> Result<i32> {
    // The pre-action config feeds the online probe: the daemon still listens
    // on the values that were in effect before this write. A broken config
    // file must not block the action itself (the probe is advisory, and
    // `--edit` is exactly how a broken file gets repaired) — the probe then
    // falls back to the built-in default address.
    let pre_config = client::load_config(config_path).unwrap_or_else(|_| DaemonConfig::empty());

    if !gets.is_empty() {
        // Validate every key first — an unknown key answers nothing.
        let text = match std::fs::read_to_string(config_path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(e).with_context(|| format!("cannot read {}", config_path.display()));
            }
        };
        let mut out = Vec::new();
        for k in gets {
            match config::config_effective_value(text.as_deref(), k) {
                Ok(v) => out.push((k.clone(), v)),
                Err(e) => {
                    eprintln!("ak: error: {e:#}");
                    return Ok(EXIT_CONFIG);
                }
            }
        }
        if out.len() == 1 {
            println!("{}", out[0].1);
        } else {
            for (k, v) in &out {
                println!("{k}={v}");
            }
        }
        return Ok(EXIT_OK);
    }

    if !sets.is_empty() {
        let parsed = match config::parse_sets(sets) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                return Ok(EXIT_CONFIG);
            }
        };
        if !config_path.exists() {
            eprintln!(
                "ak: error: no daemon config at {} — run `ak config --init` first",
                config_path.display()
            );
            return Ok(EXIT_CONFIG);
        }
        let text = std::fs::read_to_string(config_path)
            .with_context(|| format!("cannot read {}", config_path.display()))?;
        let rendered = match config::config_apply_sets(&text, &parsed) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                return Ok(EXIT_CONFIG);
            }
        };
        if let Err(e) = config::atomic_write_daemon_config(config_path, &rendered) {
            eprintln!("ak: error: {e:#}");
            return Ok(EXIT_CONFIG);
        }
        for (k, kv) in &parsed {
            println!("set {k} = {kv}");
        }
        if let Some(hint) = config_sync_hint(&pre_config, reload_attached) {
            println!("{hint}");
        }
        return Ok(EXIT_OK);
    }

    if !deletes.is_empty() {
        if !config_path.exists() {
            eprintln!(
                "ak: error: no daemon config at {} — run `ak config --init` first",
                config_path.display()
            );
            return Ok(EXIT_CONFIG);
        }
        let text = std::fs::read_to_string(config_path)
            .with_context(|| format!("cannot read {}", config_path.display()))?;
        let rendered = match config::config_apply_deletes(&text, deletes) {
            Ok(config::DeleteOutcome::Changed(r)) => Some(r),
            Ok(config::DeleteOutcome::NoChange) => None,
            Err(e) => {
                eprintln!("ak: error: {e:#}");
                return Ok(EXIT_CONFIG);
            }
        };
        match rendered {
            Some(r) => {
                if let Err(e) = config::atomic_write_daemon_config(config_path, &r) {
                    eprintln!("ak: error: {e:#}");
                    return Ok(EXIT_CONFIG);
                }
                for k in deletes {
                    println!("deleted {k}");
                }
                if let Some(hint) = config_sync_hint(&pre_config, reload_attached) {
                    println!("{hint}");
                }
            }
            None => {
                println!("no change: {} was not set", deletes.join(", "));
            }
        }
        return Ok(EXIT_OK);
    }

    if edit {
        let code = edit_config(config_path)?;
        if code == EXIT_OK
            && let Some(hint) = config_sync_hint(&pre_config, reload_attached)
        {
            println!("{hint}");
        }
        return Ok(code);
    }

    if init {
        if config_path.exists() {
            eprintln!(
                "ak: error: {} already exists — refusing to initialize over an existing \
                 config (delete it first or use `ak config --edit`)",
                config_path.display()
            );
            return Ok(EXIT_CONFIG);
        }
        let rep = config::config_init(config_path)?;
        println!("created {}", rep.config_file.display());
        println!("created app dir {}", rep.app_dir.display());
        if rep.sample_created {
            println!("created {}", rep.sample_file.display());
        } else {
            println!("kept existing {}", rep.sample_file.display());
        }
        println!("next: `ak config --edit` to customize, `ak compose <dir>` to register apps");
        if let Some(hint) = config_sync_hint(&pre_config, reload_attached) {
            println!("{hint}");
        }
        return Ok(EXIT_OK);
    }

    unreachable!("an action was selected (dispatch checks the flags)")
}

/// Content written when `edit` creates a missing config file.
const EDIT_SEED: &str = "\
# appkeeper daemon config — every field is optional; built-in defaults apply
# for anything omitted. Annotated templates live in the repository:
#   conf/daemon.toml  (this file)    conf/app.toml  (per-app deployment)
";

/// Launch the user's editor on the daemon config, then validate the result.
///
/// `$VISUAL` wins over `$EDITOR` (standard precedence); both fall back to a
/// platform default. A missing config file is created (with parents) seeded
/// with `EDIT_SEED`, so first-time setup via `ak config --edit` works.
/// Returns the process exit code: `EXIT_OK` when the config is valid (or
/// absent, meaning defaults), `EXIT_CONFIG` when the editor left an invalid
/// file behind; launching the editor itself fails with `Err`.
fn edit_config(config_path: &Path) -> Result<i32> {
    let from_env = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
    let editor = from_env("VISUAL")
        .or_else(|| from_env("EDITOR"))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });
    edit_config_with(&editor, config_path)
}

fn edit_config_with(editor: &str, config_path: &Path) -> Result<i32> {
    if !config_path.exists() {
        if let Some(dir) = config_path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create config dir {}", dir.display()))?;
        }
        std::fs::write(config_path, EDIT_SEED)
            .with_context(|| format!("cannot create {}", config_path.display()))?;
        println!("created {}", config_path.display());
    }

    let mut argv = config::split_command(editor);
    let prog = argv.drain(..).next().context("editor command is empty")?;
    let status = std::process::Command::new(prog)
        .args(argv)
        .arg(config_path)
        .status()
        .with_context(|| format!("cannot launch editor {editor:?}"))?;
    if !status.success() {
        bail!("editor {editor:?} exited with {status}");
    }

    // Report what the edit produced, mirroring `validate` wording.
    let (cfg, existed) = match DaemonConfig::load_or_default(config_path) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("ak: daemon config is invalid:\n{e:#}");
            return Ok(EXIT_CONFIG);
        }
    };
    if let Err(e) = cfg.validate() {
        eprintln!("ak: daemon config is invalid:\n{e:#}");
        return Ok(EXIT_CONFIG);
    }
    if existed {
        println!("OK: daemon config at {} is valid", config_path.display());
    } else {
        println!(
            "OK: no daemon config at {} (built-in defaults in effect)",
            config_path.display()
        );
    }
    Ok(EXIT_OK)
}

// -- daemon -----------------------------------------------------------------
/// `daemon start` is the only daemon run entry (`--foreground` for the
/// attached form, `--service <name>` for the SCM-managed form). The web
/// console is config-driven: its initial state comes from the `[webui]`
/// section of the daemon config (absent = off), and `ak config --reload`
/// converges it later at runtime.
///
/// `service_name` is set when the Windows Service Control Manager starts the
/// daemon (`ak daemon start --service <name>`); `None` is plain console mode.
fn run_daemon(config_path: &Path, service_name: Option<&str>) -> Result<()> {
    #[cfg(windows)]
    if let Some(service_name) = service_name {
        return service::run_windows_service(config_path, service_name);
    }
    #[cfg(not(windows))]
    if service_name.is_some() {
        // Usage-class error (control-plane spec exit-code contract): 2, not
        // the generic 1 an `anyhow::bail!` would map to.
        eprintln!("ak: error: `--service` is only supported on Windows (Service Control Manager)");
        std::process::exit(EXIT_CONFIG);
    }
    run_daemon_console(config_path)
}

/// Foreground/console daemon: `ak daemon start --foreground` without
/// `--service`.
fn run_daemon_console(config_path: &Path) -> Result<()> {
    let sup = run_daemon_core(config_path)?;
    install_stop_signals(&sup)?;
    sup.run();
    Ok(())
}

/// Wire the console daemon's stop signals to the existing shutdown intent.
///
/// Unix (handle-daemon-quit-signal D1/D2): SIGINT, SIGTERM and SIGQUIT all
/// feed one self-pipe notifier thread, which only raises
/// [`Supervisor::request_shutdown`]. The signal actions stay installed for the
/// rest of the process, so a repeated delivery during a graceful stop cannot
/// fall back to the default (terminating) action; the intent itself is
/// idempotent (design D3). An installation failure aborts startup rather than
/// entering the supervised loop unprotected.
///
/// Windows keeps the `ctrlc` Ctrl+C path here; the SCM service shell
/// (`service::run_windows_service`) is a separate entry and is untouched.
fn install_stop_signals(sup: &Arc<Supervisor>) -> Result<()> {
    #[cfg(unix)]
    {
        let sup = sup.clone();
        shutdown_signal::install(move || sup.request_shutdown())?;
        info!(
            "ak {} running (Ctrl+C / SIGTERM / SIGQUIT to stop)",
            env!("CARGO_PKG_VERSION")
        );
    }
    #[cfg(not(unix))]
    {
        let sup = sup.clone();
        ctrlc::set_handler(move || {
            info!("shutdown signal received");
            sup.request_shutdown();
        })
        .context("failed to install Ctrl+C handler")?;
        info!("ak {} running (Ctrl+C to stop)", env!("CARGO_PKG_VERSION"));
    }
    Ok(())
}

/// Load config, wire the supervisor and its sidecar threads, bind the API and
/// bootstrap the registry. Shared by console mode and Windows service mode.
fn run_daemon_core(config_path: &Path) -> Result<Arc<Supervisor>> {
    let (config, existed) = DaemonConfig::load_or_default(config_path)
        .with_context(|| format!("failed to load daemon config {}", config_path.display()))?;
    if !existed {
        info!(
            "no daemon config at {} — starting empty with built-in defaults",
            config_path.display()
        );
    }

    // Honor RUST_LOG over the config level. In background mode the launcher
    // points us at the daemon's own log file, which rotates with the same
    // 50MB/2/gzip contract as program logs (log-management spec); foreground
    // and service modes keep stderr.
    let mut logger = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(&config.daemon.log_level),
    );
    if let Some(path) = std::env::var_os(pump::DAEMON_LOG_ENV) {
        let path = std::path::PathBuf::from(path);
        match pump::RotatingWriter::open(
            path.clone(),
            config::DEFAULT_LOG_MAX_SIZE,
            config::DEFAULT_LOG_ROTATE_KEEP,
        ) {
            Ok(writer) => {
                logger.target(env_logger::Target::Pipe(Box::new(writer)));
            }
            Err(e) => eprintln!(
                "ak: warning: cannot open the daemon log {}: {e}; falling back to stderr",
                path.display()
            ),
        }
    }
    logger.try_init().ok();
    info!(
        "daemon config: {}{}",
        config_path.display(),
        if existed { "" } else { " (absent)" }
    );

    // Capture the console intent before `config` is moved into the supervisor.
    // No previous intent exists: an `auto` token is generated here (design D4).
    let webui_intent = supervisor::WebuiIntent::from_config(&config, None);

    let config_dir = config_dir_of(config_path);
    let sup = Supervisor::new(config, &config_dir)?;
    sup.set_config_path(config_path);

    // 服务托管识别 (harden-daemon-autostart 4.3): judge the service manager
    // once at startup — Linux sees the systemd-injected `INVOCATION_ID`,
    // Windows the `--service` run mode — and inject the result before the
    // control endpoint is bound, so the projection (`managed_by`) and the
    // shutdown gate only ever see a settled answer.
    sup.set_managed_by(service::managed_source(
        service::Platform::current(),
        service::windows_service_mode(),
        &|key| std::env::var(key).ok(),
    ));

    // Web console manager: converges the running console to the latest
    // intent (published here for startup and by `reload` later). Bind
    // failures degrade non-fatally; the manager exits with the daemon.
    sup.webui.set_desired(webui_intent);
    {
        let sup2 = sup.clone();
        std::thread::Builder::new()
            .name("webui-manager".into())
            .spawn(move || supervisor::webui_manager_loop(sup2))
            .context("failed to spawn webui manager thread")?;
    }

    // Metrics sampler: 1 Hz read-only sideband (CPU/RSS + log rates). Runs
    // for the daemon; exits with it. Its failure only degrades metric
    // fields to null.
    metrics::spawn_sampler(sup.clone());

    // Health checker thread: probes due tasks, reports back into the state
    // and enqueues restarts for restart_on_unhealthy programs. Shared with
    // the dev host (`supervisor::spawn_health_checker`, add-dev-webui D3).
    supervisor::spawn_health_checker(sup.clone())?;

    // Bind the control endpoint first so a conflict (a live instance, or a
    // non-socket file at the path) fails fast and clearly, then serve
    // connections on a background thread while the main thread supervises.
    let listener = server::bind(&sup)?;
    {
        let sup2 = sup.clone();
        std::thread::Builder::new()
            .name("api-accept".into())
            .spawn(move || server::serve(sup2, listener))
            .context("failed to spawn api accept loop")?;
    }

    // Bootstrap the registry; the caller decides how to wait for shutdown
    // (Ctrl+C handler in console mode, SCM status reporting in service mode).
    sup.bootstrap()?;
    Ok(sup)
}

#[cfg(test)]
#[cfg(unix)] // every test in here needs a real editor process (/bin/sh)
mod edit_tests {
    static EDIT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use super::*;

    #[cfg(unix)]
    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ak-test-edit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    #[cfg(unix)]
    fn edit_creates_missing_config_and_passes() {
        let _guard = EDIT_TEST_LOCK.lock().unwrap();
        let dir = temp_root("create");
        let path = dir.join("nested").join("daemon.toml");
        // `true` exits 0 without touching the file.
        let code = edit_config_with("true", &path).unwrap();
        assert_eq!(code, EXIT_OK);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# appkeeper daemon config"),
            "seed missing: {text:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn edit_reports_invalid_result_with_config_exit_code() {
        // Spawning a real editor process here is flaky under full-parallel
        // test load (observed sporadic failures only in `cargo test` runs);
        // serialize the editor-spawning tests.
        let _guard = EDIT_TEST_LOCK.lock().unwrap();
        let dir = temp_root("invalid");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.toml");
        std::fs::write(&path, "").unwrap();
        let script = dir.join("fake-editor.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf 'bogus_field = 1\\n' > \"$1\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let code = edit_config_with(script.to_str().unwrap(), &path).unwrap();
        assert_eq!(code, EXIT_CONFIG);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn editor_must_exist() {
        let dir = temp_root("noeditor");
        let path = dir.join("daemon.toml");
        let r = edit_config_with("ak-definitely-not-an-editor", &path);
        assert!(r.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn editor_abnormal_exit_is_an_error() {
        // Spec: 编辑器异常退出以非零码退出（Err bubbles up to EXIT_ERROR）.
        let _guard = EDIT_TEST_LOCK.lock().unwrap();
        let dir = temp_root("abnormal");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.toml");
        std::fs::write(&path, "[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        let script = dir.join("fake-editor.sh");
        std::fs::write(&script, "#!/bin/sh\nexit 3\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let r = edit_config_with(script.to_str().unwrap(), &path);
        assert!(
            r.is_err(),
            "an editor that exits non-zero must fail the command"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[daemon]\nsocket = \"/tmp/ak.sock\"\n",
            "the file keeps its pre-edit content"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    /// A private control endpoint for tests: the mock control plane binds it
    /// before the client is allowed to connect, so there is no startup race.
    fn mock_socket(tag: &str) -> (PathBuf, crate::transport::Listener) {
        let dir = std::env::temp_dir().join(format!("ak-test-mock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ak.sock");
        let ep = crate::transport::Endpoint::parse(&socket.display().to_string()).unwrap();
        let listener = ep.bind().unwrap();
        (socket, listener)
    }

    fn config_with_socket(socket: &Path) -> DaemonConfig {
        toml::from_str(&format!(
            "[daemon]\nsocket = {:?}\n",
            socket.to_string_lossy()
        ))
        .unwrap()
    }

    /// A reachable daemon whose reload fails must surface as an error (main
    /// maps it to a non-zero exit), never a swallowed warning — the registry
    /// changed but the daemon did not pick it up.
    #[test]
    fn reload_failure_while_online_is_an_error() {
        let (socket, mut listener) = mock_socket("reload-fail");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let mut sock = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = std::io::Read::read(&mut sock, &mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = if req.starts_with("GET /v1/health") {
                    ("200 OK", "{}")
                } else {
                    ("500 Internal Server Error", "{\"error\":\"reload boom\"}")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                std::io::Write::write_all(&mut sock, resp.as_bytes()).unwrap();
            }
        });

        let config = config_with_socket(&socket);
        let r = sync_if_online(&config);
        let err = r.err().expect("reload failure while online must error");
        assert!(
            err.to_string().contains("failed to rescan"),
            "error must explain the sync failure: {err:#}"
        );
        server.join().unwrap();
    }

    /// guard-remove-until-stopped 2.2 + add-standalone-programs D6: `ak remove`
    /// is a single online call to the daemon-owned endpoint — a bare target is
    /// a standalone program (`/v1/programs`), `<app>/all` a whole app
    /// (`/v1/apps`). It never probes/pulls up a daemon first, and it never
    /// deletes the registration record or asks for a reload/apply itself — the
    /// daemon owns all of that.
    #[test]
    fn remove_cli_is_one_online_call_and_touches_no_files() {
        let (socket, mut listener) = mock_socket("remove-cli");
        let server = std::thread::spawn(move || {
            let mut sock = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut byte = [0u8; 1];
            while !raw.ends_with(b"\r\n\r\n") {
                if std::io::Read::read(&mut sock, &mut byte).unwrap_or(0) == 0 {
                    break;
                }
                raw.push(byte[0]);
            }
            let req = String::from_utf8_lossy(&raw).to_string();
            let body = concat!(
                r#"{"app":"web","standalone":true,"config_path":"/tmp/apps/adhoc/web.toml","deleted_file":true,"#,
                r#""kept_config":null,"programs":["web"],"applied":true,"#,
                r#""result":"standalone program[web] removed; no apply needed"}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut sock, resp.as_bytes()).unwrap();
            req
        });

        let dir = std::env::temp_dir().join(format!("ak-test-remove-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("daemon.toml");
        // The record exists on disk; the client must leave it alone.
        let record = dir.join("adhoc").join("web.toml");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "[program.web]\ncommand = \"sleep\"\n").unwrap();
        std::fs::write(
            &config_path,
            format!(
                "[daemon]\nsocket = {:?}\napp_dir = {:?}\n",
                socket.to_string_lossy(),
                dir.to_string_lossy()
            ),
        )
        .unwrap();

        remove_cmd(&config_path, "web").expect("the daemon answered 200");
        let req = server.join().unwrap();
        assert!(
            req.starts_with("POST /v1/programs/web/remove HTTP/1.1\r\n"),
            "a bare target is a standalone program: {req}"
        );
        assert!(
            !req.contains("/v1/health")
                && !req.contains("/v1/apply")
                && !req.contains("/v1/reload"),
            "no implicit pull-up / follow-up sync: {req}"
        );
        assert!(
            record.exists(),
            "the CLI never deletes registration files itself"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D6/3.5a: `<app>/all` addresses the whole app through the app endpoint;
    /// the CLI never rewrites it into a program name.
    #[test]
    fn remove_cli_app_all_routes_to_the_app_endpoint() {
        let (socket, mut listener) = mock_socket("remove-app-all");
        let server = std::thread::spawn(move || {
            let mut sock = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut byte = [0u8; 1];
            while !raw.ends_with(b"\r\n\r\n") {
                if std::io::Read::read(&mut sock, &mut byte).unwrap_or(0) == 0 {
                    break;
                }
                raw.push(byte[0]);
            }
            let req = String::from_utf8_lossy(&raw).to_string();
            let body = concat!(
                r#"{"app":"web","standalone":false,"config_path":"/tmp/apps/web.toml","deleted_file":true,"#,
                r#""kept_config":null,"programs":["api"],"applied":true,"#,
                r#""result":"app[web] removed; no apply needed"}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut sock, resp.as_bytes()).unwrap();
            req
        });
        let dir = std::env::temp_dir().join(format!("ak-test-remove-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("daemon.toml");
        std::fs::write(
            &config_path,
            format!("[daemon]\nsocket = {:?}\n", socket.to_string_lossy()),
        )
        .unwrap();
        remove_cmd(&config_path, "web/all").expect("the daemon answered 200");
        let req = server.join().unwrap();
        assert!(
            req.starts_with("POST /v1/apps/web/remove HTTP/1.1\r\n"),
            "`<app>/all` fans out through the app endpoint: {req}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: registry ops are offline-first; unreachable daemon means
    /// nothing to sync — silent success.
    #[test]
    fn offline_sync_is_a_silent_success() {
        // Nothing is bound at this path, so the probe cannot succeed.
        let config = config_with_socket(Path::new("/tmp/ak-test-mock-absent/ak.sock"));
        sync_if_online(&config).expect("offline sync must be a silent success");
    }

    /// add --apply online: the daemon is already healthy, so no spawn happens
    /// (online short-circuit) and one app-scoped apply is sent; the rendered
    /// control-plane result comes back (fake daemon, sync_tests style).
    #[test]
    fn add_apply_online_runs_app_scoped_apply() {
        let (socket, mut listener) = mock_socket("apply-online");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let mut sock = listener.accept().unwrap();
                // Read the full request: headers to the blank line, then the
                // Content-Length body (it may arrive in a separate segment).
                let mut raw = Vec::new();
                let mut byte = [0u8; 1];
                while !raw.ends_with(b"\r\n\r\n") {
                    if std::io::Read::read(&mut sock, &mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    raw.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&raw).to_string();
                let len: usize = head
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut body_bytes = vec![0u8; len];
                if len > 0 {
                    std::io::Read::read_exact(&mut sock, &mut body_bytes).unwrap();
                }
                let req = format!(
                    "{}{}",
                    head.lines().next().unwrap_or(""),
                    String::from_utf8_lossy(&body_bytes)
                );
                let (status, body) = if req.starts_with("GET /v1/health") {
                    ("200 OK", "{}".to_string())
                } else {
                    assert!(req.starts_with("POST /v1/apply"), "apply is POSTed: {req}");
                    assert!(
                        req.contains("\"app\": \"abc\"") || req.contains("\"app\":\"abc\""),
                        "app scope rides in the body: {req}"
                    );
                    (
                        "200 OK",
                        "{\"result\":\"changed:\\n  abc.abc -> start\"}".to_string(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                std::io::Write::write_all(&mut sock, resp.as_bytes()).unwrap();
            }
        });

        let dir = std::env::temp_dir().join(format!("ak-test-apply-online-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("daemon.toml");
        std::fs::write(&config_path, "").unwrap();
        let config = config_with_socket(&socket);
        match apply_after_add(&config, &config_path, "abc") {
            AddApplyOutcome::Applied(text) => {
                assert!(text.contains("abc.abc -> start"), "result text: {text}");
            }
            other => panic!("online add --apply must be Applied, got {other:?}"),
        }
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod config_cmd_tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ak-test-cmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // -- clap: parsing and action mutual exclusion (task 1.1) ----------------

    #[test]
    fn clap_config_repeated_set_parses() {
        let cli =
            Cli::try_parse_from(["appkeeper", "config", "--set", "port=1", "--set", "host=x"])
                .unwrap();
        match cli.cmd {
            Some(Cmd::Config {
                set,
                get,
                delete,
                edit,
                init,
                reload,
            }) => {
                assert_eq!(set, vec!["port=1", "host=x"]);
                assert!(get.is_empty() && delete.is_empty() && !edit && !init && !reload);
            }
            other => panic!("expected Config, got {other:?}"),
        }
    }

    #[test]
    fn clap_config_bare_action_flags_parse() {
        let cli = Cli::try_parse_from(["appkeeper", "config", "--edit"]).unwrap();
        assert!(matches!(cli.cmd, Some(Cmd::Config { edit: true, .. })));
        let cli = Cli::try_parse_from(["appkeeper", "config", "--init"]).unwrap();
        assert!(matches!(cli.cmd, Some(Cmd::Config { init: true, .. })));
        // Bare `config` parses too — dispatch then prints help with exit 0.
        let cli = Cli::try_parse_from(["appkeeper", "config"]).unwrap();
        match cli.cmd {
            Some(Cmd::Config {
                set,
                get,
                delete,
                edit,
                init,
                reload,
            }) => {
                assert!(set.is_empty() && get.is_empty() && delete.is_empty());
                assert!(!edit && !init && !reload);
            }
            other => panic!("expected Config, got {other:?}"),
        }
    }

    #[test]
    fn clap_config_actions_are_mutually_exclusive() {
        // One class of action per call (spec: 动作互斥).
        let combos: &[&[&str]] = &[
            &["--init", "--get", "port"],
            &["--set", "port=1", "--delete", "port"],
            &["--set", "port=1", "--get", "port"],
            &["--get", "port", "--delete", "port"],
            &["--edit", "--init"],
            &["--edit", "--set", "port=1"],
            &["--edit", "--get", "port"],
            &["--edit", "--delete", "port"],
            &["--init", "--set", "port=1"],
            &["--init", "--delete", "port"],
        ];
        for combo in combos {
            let mut argv = vec!["appkeeper", "config"];
            argv.extend_from_slice(combo);
            let r = Cli::try_parse_from(&argv);
            assert!(r.is_err(), "config {combo:?} must be rejected");
        }
    }

    #[test]
    fn config_no_action_prints_help_and_exits_zero() {
        // Spec: 无任何动作 flag 时打印五个动作 flag 的用法说明并以 0 退出。
        // dispatch renders the subcommand help and returns Ok (exit 0); the
        // usage content itself is asserted by the e2e config pass (K13).
        let cli = Cli::try_parse_from(["appkeeper", "config"]).unwrap();
        dispatch(&cli).expect("bare `ak config` must exit 0");
    }

    // -- orchestration: exit codes over real temp files -----------------------

    #[test]
    fn set_missing_file_is_rejected_with_init_hint() {
        let dir = temp_root("set-missing");
        let path = dir.join("daemon.toml");
        let code = config_cmd(
            &path,
            &["socket=/tmp/ak.sock".to_string()],
            &[],
            &[],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_CONFIG, "missing file set must exit 2");
        assert!(!path.exists(), "a rejected set must not create the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_missing_file_is_rejected() {
        let dir = temp_root("del-missing");
        let path = dir.join("daemon.toml");
        let code = config_cmd(
            &path,
            &[],
            &[],
            &["socket".to_string()],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_CONFIG);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_missing_file_answers_defaults_and_exits_zero() {
        let dir = temp_root("get-missing");
        let path = dir.join("nested").join("daemon.toml");
        let code = config_cmd(
            &path,
            &[],
            &["socket".to_string()],
            &[],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK, "--get on a missing file is all defaults");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_get_delete_roundtrip_over_a_real_file() {
        let dir = temp_root("roundtrip");
        let path = dir.join("daemon.toml");
        std::fs::write(&path, "[daemon]\nsocket = \"/tmp/old.sock\"\n").unwrap();

        // set: exit 0, value lands on disk.
        let code = config_cmd(
            &path,
            &[
                "socket=/tmp/new.sock".to_string(),
                "log_level=debug".to_string(),
            ],
            &[],
            &[],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("socket = \"/tmp/new.sock\"") && text.contains("log_level = \"debug\""),
            "{text}"
        );
        // A rejected set leaves the file byte-identical.
        let before = text.clone();
        let code = config_cmd(
            &path,
            &["socket=".to_string()],
            &[],
            &[],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_CONFIG, "an empty socket exits 2");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // A removed key is refused with an explanation and writes nothing.
        let code = config_cmd(
            &path,
            &["port=8080".to_string()],
            &[],
            &[],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_CONFIG, "a removed key exits 2");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

        // delete: exit 0, key gone; second delete of an absent key is still 0.
        let code = config_cmd(
            &path,
            &[],
            &[],
            &["socket".to_string()],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("/tmp/new.sock"), "{text}");
        assert!(
            text.contains("log_level = \"debug\""),
            "untouched key kept: {text}"
        );
        let before = text.clone();
        let code = config_cmd(
            &path,
            &[],
            &[],
            &["socket".to_string()],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK, "absent-key delete is idempotent success");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_unknown_key_is_rejected_with_config_exit_code() {
        let dir = temp_root("get-unknown");
        let path = dir.join("daemon.toml");
        std::fs::write(&path, "[daemon]\nsocket = \"/tmp/ak.sock\"\n").unwrap();
        let code = config_cmd(&path, &[], &["foo".to_string()], &[], false, false, false).unwrap();
        assert_eq!(code, EXIT_CONFIG, "an unknown --get key must exit 2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_multiple_targets_in_one_call() {
        // --delete is repeatable (spec): several targets go in one call.
        let dir = temp_root("del-multi");
        let path = dir.join("daemon.toml");
        std::fs::write(
            &path,
            "[daemon]\n# socket note\nsocket = \"/tmp/old.sock\"\nlog_level = \"debug\"\nlog_buffer_size = \"4MB\"\n",
        )
        .unwrap();
        let code = config_cmd(
            &path,
            &[],
            &[],
            &["socket".to_string(), "log_buffer_size".to_string()],
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("/tmp/old.sock") && !text.contains("log_buffer_size"),
            "{text}"
        );
        assert!(
            text.contains("log_level = \"debug\""),
            "the untouched key survives: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_creates_workspace_and_second_init_is_rejected() {
        let dir = temp_root("init");
        let path = dir.join("conf").join("daemon.toml");
        let code = config_cmd(&path, &[], &[], &[], false, true, false).unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(path.is_file());
        assert!(dir.join("conf/app.d/example.toml.sample").is_file());
        // Second init on the existing config: exit 2, file untouched.
        let before = std::fs::read_to_string(&path).unwrap();
        let code = config_cmd(&path, &[], &[], &[], false, true, false).unwrap();
        assert_eq!(code, EXIT_CONFIG);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_then_set_then_get_roundtrip() {
        let dir = temp_root("init-flow");
        let path = dir.join("daemon.toml");
        assert_eq!(
            config_cmd(&path, &[], &[], &[], false, true, false).unwrap(),
            EXIT_OK
        );
        // set on the init-produced file works (8-key template is legal).
        assert_eq!(
            config_cmd(
                &path,
                &["monitor_interval=2.5".to_string()],
                &[],
                &[],
                false,
                false,
                false
            )
            .unwrap(),
            EXIT_OK
        );
        assert_eq!(
            config_cmd(
                &path,
                &[],
                &["monitor_interval".to_string()],
                &[],
                false,
                false,
                false
            )
            .unwrap(),
            EXIT_OK
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- online probe (task 4.1): mock daemon, both branches ------------------

    /// A /v1/health answerer on a private control socket, sync_tests style.

    /// A private control endpoint for tests: the mock control plane binds it
    /// before the client is allowed to connect, so there is no startup race.
    fn mock_socket(tag: &str) -> (PathBuf, crate::transport::Listener) {
        let dir = std::env::temp_dir().join(format!("ak-test-mock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ak.sock");
        let ep = crate::transport::Endpoint::parse(&socket.display().to_string()).unwrap();
        let listener = ep.bind().unwrap();
        (socket, listener)
    }

    fn config_with_socket(socket: &Path) -> DaemonConfig {
        toml::from_str(&format!(
            "[daemon]\nsocket = {:?}\n",
            socket.to_string_lossy()
        ))
        .unwrap()
    }

    #[test]
    fn sync_hint_online_suggests_reload() {
        let (socket, mut listener) = mock_socket("sync-online");
        let server = std::thread::spawn(move || {
            let mut sock = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = std::io::Read::read(&mut sock, &mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(
                req.starts_with("GET /v1/health"),
                "probe hits /v1/health: {req}"
            );
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                        Content-Length: 2\r\nConnection: close\r\n\r\n{}";
            std::io::Write::write_all(&mut sock, resp.as_bytes()).unwrap();
        });
        let config = config_with_socket(&socket);
        let msg = config_sync_hint(&config, false).expect("online hint");
        assert!(msg.contains("online") && msg.contains("reload"), "{msg}");
        assert!(
            msg.contains("ak config --reload"),
            "the hint names the migrated entry point: {msg}"
        );
        server.join().unwrap();
    }

    #[test]
    fn sync_hint_offline_names_next_start() {
        let config = config_with_socket(Path::new("/tmp/ak-test-mock-absent/ak.sock"));
        let msg = config_sync_hint(&config, false).expect("offline hint");
        assert!(
            msg.contains("offline") && msg.contains("next start"),
            "{msg}"
        );
    }

    /// A write combined with `--reload` prints no "run the reload" hint — the
    /// reload follows in the same command (configuration spec).
    #[test]
    fn sync_hint_suppressed_when_reload_is_attached() {
        let config = config_with_socket(Path::new("/tmp/ak-test-mock-absent/ak.sock"));
        assert!(config_sync_hint(&config, true).is_none());
    }
}

// ---------------------------------------------------------------------------
// tests: the client `run` verb, the `daemon` entry, the removed daemon-form
// interception, `log` multi-name and `status --json`
// (cli-revamp tasks 2.1 / 2.2 / 2.3; daemon-subcommand tasks 1.x / 2.x / 4.1)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod cli_verb_tests {
    use super::*;

    fn parse(argv: &[&str]) -> Cli {
        let mut full = vec!["appkeeper"];
        full.extend_from_slice(argv);
        Cli::try_parse_from(&full).unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"))
    }

    fn parse_err(argv: &[&str]) -> String {
        let mut full = vec!["appkeeper"];
        full.extend_from_slice(argv);
        Cli::try_parse_from(&full)
            .err()
            .unwrap_or_else(|| panic!("{argv:?} must be rejected"))
            .to_string()
    }

    /// `daemon` is a subcommand family (control-plane / background-daemon
    /// specs): `start` carries `--foreground` and the hidden `--service`;
    /// `install`/`uninstall` keep the former `service` flags verbatim;
    /// `shutdown` is the client stop; bare `daemon` parses to no subcommand
    /// (dispatch turns that into the exit-2 usage error).
    #[test]
    fn daemon_subcommand_parses() {
        match parse(&["daemon"]).cmd {
            Some(Cmd::Daemon { cmd: None }) => {}
            other => panic!("expected bare Daemon, got {other:?}"),
        }
        let cli = parse(&["daemon", "start"]);
        assert!(matches!(
            cli.cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Start {
                    foreground: false,
                    service: None
                })
            })
        ));
        let cli = parse(&["daemon", "start", "--foreground"]);
        assert!(matches!(
            cli.cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Start {
                    foreground: true,
                    ..
                })
            })
        ));
        // The hidden service marker conflicts with --foreground.
        let cli = parse(&["daemon", "start", "--service", "ak"]);
        assert!(matches!(
            cli.cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Start {
                    service: Some(ref s),
                    ..
                })
            }) if s == "ak"
        ));
        assert!(
            parse_err(&["daemon", "start", "--foreground", "--service", "ak"])
                .contains("cannot be used with")
        );
        // The global `-c/--config` keeps working in both positions.
        let cli = parse(&["-c", "/tmp/x.toml", "daemon", "start"]);
        assert!(matches!(
            cli.cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Start { .. })
            })
        ));
        assert_eq!(cli.config.as_deref(), Some(Path::new("/tmp/x.toml")));
        // `install` keeps the whole former service flag set.
        let cli = parse(&[
            "daemon",
            "install",
            "--now",
            "--force",
            "--name",
            "ak",
            "--desc",
            "d",
            "--user",
            "u",
            "--restart",
            "on-failure",
        ]);
        match cli.cmd {
            Some(Cmd::Daemon {
                cmd:
                    Some(DaemonCmd::Install {
                        start,
                        force,
                        name,
                        desc,
                        user,
                        restart,
                        ..
                    }),
            }) => {
                assert!(start && force);
                assert_eq!(name.as_deref(), Some("ak"));
                assert_eq!(desc.as_deref(), Some("d"));
                assert_eq!(user.as_deref(), Some("u"));
                assert_eq!(restart, service::RestartPolicy::OnFailure);
            }
            other => panic!("expected daemon install, got {other:?}"),
        }
        assert!(matches!(
            parse(&["daemon", "uninstall", "--unit-file", "/etc/x.service"]).cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Uninstall { .. })
            })
        ));
        assert!(matches!(
            parse(&["daemon", "shutdown"]).cmd,
            Some(Cmd::Daemon {
                cmd: Some(DaemonCmd::Shutdown)
            })
        ));
        // The removed `--detach` flag no longer exists.
        assert!(parse_err(&["daemon", "--detach"]).contains("unexpected argument"));
    }

    /// Bare `ak` (cmd = None) prints the full help to stdout and exits 0 —
    /// it must never start the daemon (design D1 / control-plane spec).
    #[test]
    fn bare_ak_is_help_exit_zero() {
        let cli = Cli::try_parse_from(["appkeeper"]).unwrap();
        assert!(cli.cmd.is_none(), "no subcommand parses to cmd = None");
        // dispatch prints `render_help` to stdout and returns Ok (exit 0).
        dispatch(&cli).expect("bare `ak` must be a successful no-op");
        // The help the branch renders is the full `ak --help` text, which
        // lists both the daemon entry and the client verb.
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("daemon"), "help lists the daemon entry");
        assert!(help.contains("run"), "help lists the run verb");
    }

    /// 5.5 / D9: the top-level `Examples:` block is under five lines, covers
    /// the three target spellings, and contains no removed `--app` or a bare
    /// app-name whole-group example.
    #[test]
    fn top_level_examples_cover_the_target_grammar() {
        let help = Cli::command().render_help().to_string();
        let examples = help
            .split("Examples:")
            .nth(1)
            .expect("the help has an Examples section");
        let lines: Vec<&str> = examples
            .lines()
            .filter(|l| l.trim_start().starts_with("ak "))
            .collect();
        assert!(lines.len() <= 6, "at most six examples: {lines:?}");
        let joined = lines.join("\n");
        assert!(joined.contains("ak daemon start"), "{joined}");
        assert!(joined.contains("ak run -- "), "{joined}");
        assert!(
            joined.contains("ak start npx"),
            "single-program example: {joined}"
        );
        assert!(
            joined.contains("<app>/<program>"),
            "the comment names the app-internal spelling: {joined}"
        );
        assert!(
            joined.contains("ak stop gateway/all"),
            "whole-app example: {joined}"
        );
        assert!(!joined.contains("--app"), "no removed flag: {joined}");
        // No example addresses a whole app by a bare app name.
        assert!(
            !lines.iter().any(|l| l.trim() == "ak stop gateway"),
            "{joined}"
        );
    }

    /// 5.4 / D6: the removed `--app` flag is intercepted with the migration
    /// hint (`run` names with `--name`, management verbs take a positional
    /// target).
    #[test]
    fn removed_app_flag_migration_hints() {
        let s = |xs: &[&str]| {
            removed_app_flag_form(&xs.iter().map(|x| x.to_string()).collect::<Vec<_>>())
                .map(str::to_string)
        };
        assert_eq!(s(&["run", "--app", "web"]).as_deref(), Some("run"));
        assert_eq!(s(&["run", "--app=web"]).as_deref(), Some("run"));
        assert_eq!(s(&["start", "--app", "demo"]).as_deref(), Some("start"));
        assert_eq!(
            s(&["-c", "/tmp/x.toml", "stop", "--app", "demo"]).as_deref(),
            Some("stop")
        );
        assert_eq!(s(&["apply", "--app", "demo"]).as_deref(), Some("apply"));
        assert_eq!(s(&["remove", "--app", "demo"]).as_deref(), Some("remove"));
        // After `--` it belongs to the run command line.
        assert_eq!(s(&["run", "--", "python", "--app", "web"]), None);
        // Other verbs are untouched.
        assert_eq!(s(&["compose", "--app", "x"]), None);
        assert_eq!(s(&[]), None);
        let run_hint = removed_app_flag_hint("run");
        assert!(run_hint.contains("--name"), "{run_hint}");
        let start_hint = removed_app_flag_hint("start");
        assert!(start_hint.contains("<app>/all"), "{start_hint}");
    }

    /// D1 / 2.1/2.3: the removed `--id` is intercepted before clap on
    /// `compose`/`run` (never after `--`), and the hint names `--name`.
    #[test]
    fn removed_id_flag_migration_hints() {
        let s = |xs: &[&str]| {
            removed_id_flag_form(&xs.iter().map(|x| x.to_string()).collect::<Vec<_>>())
                .map(str::to_string)
        };
        assert_eq!(
            s(&["compose", "--id", "shop", "."]).as_deref(),
            Some("compose")
        );
        assert_eq!(
            s(&["compose", "--id=shop", "."]).as_deref(),
            Some("compose")
        );
        assert_eq!(
            s(&["run", "--id", "web", "--", "true"]).as_deref(),
            Some("run")
        );
        assert_eq!(
            s(&["-c", "/tmp/x.toml", "compose", "--id", "x"]).as_deref(),
            Some("compose")
        );
        // After `--` it belongs to the command line.
        assert_eq!(s(&["run", "--", "python", "--id", "x"]), None);
        // Other verbs are untouched.
        assert_eq!(s(&["ps", "--id", "x"]), None);
        assert_eq!(s(&[]), None);
        let compose_hint = removed_id_flag_hint("compose");
        assert!(compose_hint.contains("--name"), "{compose_hint}");
        assert!(compose_hint.contains("record"), "{compose_hint}");
        let run_hint = removed_id_flag_hint("run");
        assert!(run_hint.contains("--name"), "{run_hint}");
    }

    /// 5.1 / D1: a run `--name` is a program name — `/` (target syntax) is
    /// rejected with exit 2 by the shared validator.
    #[test]
    fn run_name_rejects_target_syntax() {
        assert!(crate::supervisor::validate_standalone_name("gateway/api").is_err());
        assert!(crate::supervisor::validate_standalone_name("all").is_err());
        assert!(crate::supervisor::validate_standalone_name("agent").is_ok());
    }

    /// 2.3: "description" is gone, `--id` is refused before clap, and the new
    /// flags parse: `--name` names, `--desc` describes.
    #[test]
    fn run_identity_flags_use_name_and_desc() {
        assert!(
            parse_err(&["run", "--description", "x", "--", "true"]).contains("unexpected argument")
        );
        // `--id` carries the migration hint (pre-clap interceptor).
        let hint = removed_id_flag_hint("run");
        assert!(hint.contains("--name"), "{hint}");
        assert!(hint.contains("--id"), "{hint}");
        match parse(&["run", "--name", "web", "--desc", "demo", "--cmd", "true"]).cmd {
            Some(Cmd::Run { name, desc, .. }) => {
                assert_eq!(name.as_deref(), Some("web"));
                assert_eq!(desc.as_deref(), Some("demo"));
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    /// 2.5: the help text uses "app name" for identity and exposes the new
    /// flag sets (`compose`/`run`: --name/--desc; `compose up`: --name).
    #[test]
    fn identity_help_uses_app_name_wording_and_new_flags() {
        let mut root = Cli::command();
        let compose = root
            .find_subcommand_mut("compose")
            .expect("compose subcommand")
            .render_long_help()
            .to_string();
        assert!(compose.contains("--name"), "{compose}");
        assert!(compose.contains("--desc"), "{compose}");
        assert!(!compose.contains("--id"), "{compose}");
        assert!(!compose.contains("--description"), "{compose}");

        let mut root = Cli::command();
        let run = root
            .find_subcommand_mut("run")
            .expect("run subcommand")
            .render_long_help()
            .to_string();
        assert!(run.contains("--name"), "{run}");
        assert!(run.contains("--desc"), "{run}");
        assert!(!run.contains("--id"), "{run}");
        assert!(!run.contains("--description"), "{run}");

        let mut root = Cli::command();
        let up = root
            .find_subcommand_mut("compose")
            .and_then(|c| c.find_subcommand_mut("up"))
            .expect("compose up subcommand")
            .render_long_help()
            .to_string();
        assert!(up.contains("--name"), "{up}");
        assert!(!up.contains("--id"), "{up}");
    }

    /// The removed daemon form of `run` is recognized before clap (design D2):
    /// signature = first subcommand `run` + only `-c/--config` (both positions,
    /// `--config=<path>` included) and `--detach`. Client forms never match.
    #[test]
    fn daemon_form_run_signature_detection() {
        let s = |xs: &[&str]| -> Option<bool> {
            daemon_run_form(&xs.iter().map(|x| x.to_string()).collect::<Vec<_>>())
        };
        // Daemon-form signatures: detached, config-only, mixed. Bare `run`
        // has no daemon marker — it must reach dispatch for the
        // "nothing to run" usage error (design D4), not this interceptor.
        assert_eq!(s(&["run"]), None);
        assert_eq!(s(&["run", "--detach"]), Some(true));
        assert_eq!(s(&["run", "-c", "/tmp/x.toml"]), Some(false));
        assert_eq!(s(&["run", "--config", "/tmp/x.toml"]), Some(false));
        assert_eq!(s(&["run", "--config=/tmp/x.toml"]), Some(false));
        assert_eq!(s(&["-c", "/tmp/x.toml", "run"]), Some(false));
        assert_eq!(s(&["--config=/tmp/x.toml", "run"]), Some(false));
        assert_eq!(s(&["--detach", "run"]), Some(true));
        assert_eq!(s(&["run", "--detach", "-c", "/tmp/x.toml"]), Some(true));
        // A client operand after `run` wins even when a global --config
        // precedes it: client forms are never intercepted.
        assert_eq!(s(&["-c", "/tmp/x.toml", "run", "web"]), None);
        assert_eq!(s(&["-c", "/tmp/x.toml", "run", "--", "node"]), None);
        // Client forms are never intercepted.
        assert_eq!(s(&["run", "web"]), None);
        assert_eq!(s(&["run", "--app", "demo"]), None);
        assert_eq!(s(&["run", "--", "node", "x"]), None);
        assert_eq!(s(&["run", "--cmd", "node x"]), None);
        assert_eq!(s(&["run", "--app", "web"]), None);
        assert_eq!(s(&["run", "start"]), None);
        // Other subcommands and empty argv are untouched.
        assert_eq!(s(&["ps"]), None);
        assert_eq!(s(&["daemon", "start"]), None);
        assert_eq!(s(&[]), None);
    }

    /// The bare-`run` usage error (design D4) lists the two ad-hoc forms.
    /// The bare-`run` usage error lists the two ad-hoc forms only (the start
    /// forms moved to `start`, design D2/D4).
    #[test]
    fn nothing_to_run_hint_lists_the_two_adhoc_forms() {
        let hint = run_client_forms_hint();
        assert!(hint.contains("ak run -- <cmd...>"), "{hint}");
        assert!(hint.contains("ak run --cmd"), "{hint}");
        assert!(!hint.contains("run <name>"), "{hint}");
        assert!(!hint.contains("run --app"), "{hint}");
    }

    /// `run` carries no positional start form and no `--app` flag: the
    /// naming flag is `--name`; a trailing `--app` belongs to the command
    /// line (add-standalone-programs D1).
    #[test]
    fn run_start_forms_are_gone() {
        assert!(parse_err(&["run", "web"]).contains("unexpected argument"));
        // `--app` is no longer a clap flag (the migration interceptor lives in
        // `main`; clap itself answers "unexpected argument").
        assert!(parse_err(&["run", "--app", "demo"]).contains("unexpected argument"));
        // In the trailing region `--app` is part of the command line.
        let cli = parse(&["run", "--", "python", "-c", "x", "--app", "demo"]);
        let cmd = match cli.cmd {
            Some(Cmd::Run { cmd, .. }) => cmd,
            other => panic!("expected Run, got {other:?}"),
        };
        let (argv, flags) = split_adhoc_trailing(&cmd).unwrap();
        assert_eq!(argv, vec!["python", "-c", "x", "--app", "demo"]);
        assert!(flags.name.is_none());
        // `--name` is the naming flag in the trailing region.
        let (argv, flags) = split_adhoc_trailing(&[
            "node".into(),
            "server.js".into(),
            "--name".into(),
            "worker".into(),
        ])
        .unwrap();
        assert_eq!(argv, vec!["node", "server.js"]);
        assert_eq!(flags.name.as_deref(), Some("worker"));
        // The removed `--id` is refused with the `--name` hint.
        let err =
            split_adhoc_trailing(&["node".into(), "--id".into(), "worker".into()]).unwrap_err();
        assert!(err.contains("--name"), "{err}");
    }

    /// The ad-hoc `--` form captures everything after `--` as the command
    /// region (including hyphen-leading tokens); scaffold flags riding after
    /// the command are split out at runtime.
    #[test]
    fn run_adhoc_trailing_and_cmd_str_parse() {
        let cli = parse(&["run", "--", "python", "-m", "http.server", "8000"]);
        match cli.cmd {
            Some(Cmd::Run {
                cmd, cmd_str, name, ..
            }) => {
                assert_eq!(cmd, vec!["python", "-m", "http.server", "8000"]);
                assert!(cmd_str.is_none() && name.is_none());
            }
            other => panic!("expected Run, got {other:?}"),
        }
        // Scaffold flags after the command line are split out.
        let cli = parse(&[
            "run",
            "--",
            "node",
            "server.js",
            "--name",
            "worker",
            "--restart",
            "unless-stopped",
        ]);
        let cmd = match cli.cmd {
            Some(Cmd::Run { cmd, .. }) => cmd,
            other => panic!("expected Run, got {other:?}"),
        };
        let (argv, flags) = split_adhoc_trailing(&cmd).unwrap();
        assert_eq!(argv, vec!["node", "server.js"]);
        assert_eq!(flags.name.as_deref(), Some("worker"));
        assert_eq!(flags.restart.as_deref(), Some("unless-stopped"));
        // `--flag=value` form too.
        let (argv, flags) =
            split_adhoc_trailing(&["/bin/echo".into(), "hi".into(), "--name=w2".into()]).unwrap();
        assert_eq!(argv, vec!["/bin/echo", "hi"]);
        assert_eq!(flags.name.as_deref(), Some("w2"));
        // A missing value is a diagnostic error.
        assert!(split_adhoc_trailing(&["x".into(), "--name".into()]).is_err());
        // `--cmd "<string>"` is the equivalent single-string entry.
        let cli = parse(&[
            "run",
            "--cmd",
            "python -m http.server 8000",
            "--name",
            "web",
        ]);
        match cli.cmd {
            Some(Cmd::Run {
                cmd, cmd_str, name, ..
            }) => {
                assert!(cmd.is_empty());
                assert_eq!(cmd_str.as_deref(), Some("python -m http.server 8000"));
                assert_eq!(name.as_deref(), Some("web"));
            }
            other => panic!("expected Run, got {other:?}"),
        }
        // `--app` is no longer an accepted ad-hoc naming flag.
        assert!(parse_err(&["run", "--cmd", "x", "--app", "web"]).contains("unexpected argument"));
        // The two entry forms are mutually exclusive.
        assert!(parse_err(&["run", "--cmd", "x", "--", "y"]).contains("cannot be used with"));
    }

    /// refuse-run-existing-app 1.2: `--force` is recognized in both positions
    /// (`ak run --force -- <cmd>` and `ak run -- <cmd> --force`) and takes no
    /// value; `--force=...` is rejected.
    #[test]
    fn run_adhoc_force_flag_in_both_positions() {
        // clap position (before `--`).
        match parse(&["run", "--force", "--", "python", "-m", "http.server"]).cmd {
            Some(Cmd::Run { cmd, force, .. }) => {
                assert!(force, "--force before `--`");
                let (argv, flags) = split_adhoc_trailing(&cmd).unwrap();
                assert_eq!(argv, vec!["python", "-m", "http.server"]);
                assert!(!flags.force, "nothing to split out");
            }
            other => panic!("expected Run, got {other:?}"),
        }
        // Trailing position: once the flag region starts (the first recognized
        // flag), `--force` may sit at any point inside it — same as `--name`.
        for trailing in [
            vec!["python", "-m", "http.server", "--force"],
            vec!["python", "-m", "http.server", "--name", "web", "--force"],
            vec!["python", "-m", "http.server", "--force", "--name", "web"],
            vec!["python", "-m", "http.server", "--restart", "no", "--force"],
        ] {
            let owned: Vec<String> = trailing.iter().map(|s| s.to_string()).collect();
            let (argv, flags) = split_adhoc_trailing(&owned).unwrap();
            assert_eq!(
                argv,
                vec!["python", "-m", "http.server"],
                "command split before the flag region in {trailing:?}"
            );
            assert!(flags.force, "recognized in {trailing:?}");
        }
        // The flag region starts at the first recognized flag, `--force`
        // included; the trailing tokens from there on must be scaffold flags.
        let (argv, flags) =
            split_adhoc_trailing(&["python".into(), "-c".into(), "x".into(), "--force".into()])
                .unwrap();
        assert_eq!(argv, vec!["python", "-c", "x"]);
        assert!(flags.force);
        // A command token after `--force` is an error, exactly like after
        // `--app` (the region is flags-only).
        assert!(split_adhoc_trailing(&["python".into(), "--force".into(), "-m".into()]).is_err());

        // `--force` takes no value.
        assert!(split_adhoc_trailing(&["x".into(), "--force=yes".into()]).is_err());
        // And the `--force` spelling is legal at the clap level too.
        parse(&["run", "--force", "--cmd", "python -c x"]);
    }

    /// refuse-run-existing-app 1.4: `unchanged:true` prints the fixed hint and
    /// exits 0; `--json` carries the structured `unchanged` marker.
    #[test]
    fn run_terminal_unchanged_is_a_noop() {
        let frame = serde_json::json!({
            "ok": true, "program": "web", "config_path": "/d/web.toml",
            "pid": 42, "unchanged": true,
        });
        let (code, out, err) = run_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(err.is_empty(), "{err:?}");
        assert_eq!(out, vec![UNCHANGED_HINT.to_string()]);
        // The human hint carries no pid/config noise: it is the fixed sentence.
        let joined = out.join("\n");
        assert!(joined.contains("配置无修改，不做任何动作"), "{joined}");
        assert!(!joined.contains("42"), "{joined}");

        let (code, out, _) = run_terminal_render(&frame, true);
        assert_eq!(code, EXIT_OK);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["unchanged"], true);
        assert_eq!(v["status"], "unchanged");
        assert_eq!(v["pid"], 42);
        assert_eq!(v["name"], "web");
        assert_eq!(v["config_path"], "/d/web.toml");

        // Not running: pid is null, still unchanged and exit 0.
        let stopped = serde_json::json!({
            "ok": true, "program": "web", "config_path": "/d/web.toml",
            "pid": serde_json::Value::Null, "unchanged": true,
        });
        let (code, out, _) = run_terminal_render(&stopped, false);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out, vec![UNCHANGED_HINT.to_string()]);
        let (_, out, _) = run_terminal_render(&stopped, true);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert!(v["pid"].is_null());
        assert_eq!(v["unchanged"], true);

        // A started frame is untouched by the new branch.
        let (code, out, _) = run_terminal_render(
            &serde_json::json!({
                "ok": true, "program": "web", "config_path": "/d/web.toml", "pid": 7,
            }),
            false,
        );
        assert_eq!(code, EXIT_OK);
        assert!(out.join("\n").contains("started"), "{out:?}");
    }

    /// refuse-run-existing-app 1.2: `--force` also reaches the request body —
    /// the CLI folds the clap flag and the trailing flag into one boolean. The
    /// body shape itself is asserted where the daemon parses it (`server.rs`).
    #[test]
    fn run_adhoc_force_positions_fold_into_one_flag() {
        // Effective force = clap flag OR trailing flag, in either position.
        // `ak run --force -- <cmd...>`: only the clap flag is set.
        match parse(&["run", "--force", "--", "python", "-m", "http.server"]).cmd {
            Some(Cmd::Run { cmd, force, .. }) => {
                assert!(force, "clap flag is set");
                let (_, flags) = split_adhoc_trailing(&cmd).unwrap();
                assert!(!flags.force, "the trailing region carries no --force");
            }
            other => panic!("expected Run, got {other:?}"),
        }
        // `ak run -- <cmd...> --force`: only the trailing flag is set.
        match parse(&["run", "--", "python", "-m", "http.server", "--force"]).cmd {
            Some(Cmd::Run { cmd, force, .. }) => {
                assert!(!force, "clap flag is not set");
                let (_, flags) = split_adhoc_trailing(&cmd).unwrap();
                assert!(flags.force, "the trailing region carries --force");
            }
            other => panic!("expected Run, got {other:?}"),
        }
        match parse(&["run", "--force", "--", "python"]).cmd {
            Some(Cmd::Run { force, .. }) => assert!(force),
            other => panic!("expected Run, got {other:?}"),
        }
    }

    /// An invalid `--restart` literal is rejected — at clap parse time for the
    /// flags before `--`, and at runtime for the trailing form.
    #[test]
    fn run_adhoc_restart_literal_validated() {
        for ok in ["no", "on-failure", "always", "unless-stopped"] {
            parse(&["run", "--restart", ok, "--", "x"]);
        }
        assert!(parse_err(&["run", "--restart", "never", "--", "x"]).contains("invalid value"));
        // The trailing form validates at runtime via parse_restart_literal.
        let (_, flags) =
            split_adhoc_trailing(&["x".into(), "--restart".into(), "never".into()]).unwrap();
        assert!(config::parse_restart_cli(flags.restart.as_deref().unwrap()).is_err());
    }

    /// `reload` is gone from the top level (it moved into `config --reload`).
    #[test]
    fn reload_subcommand_is_gone() {
        let e = parse_err(&["reload"]);
        assert!(
            e.contains("unrecognized subcommand") || e.contains("invalid subcommand"),
            "{e}"
        );
    }

    /// `log` takes one or more program names; `--stream` accepts both.
    #[test]
    fn log_multi_name_and_stream_both_parse() {
        let cli = parse(&["log", "web"]);
        match cli.cmd {
            Some(Cmd::Log {
                names,
                tail,
                follow,
                stream,
            }) => {
                assert_eq!(names, vec!["web"]);
                assert_eq!(tail, 20);
                assert!(!follow);
                assert_eq!(stream, "out");
            }
            other => panic!("expected Log, got {other:?}"),
        }
        let cli = parse(&[
            "log", "web", "api", "-f", "--tail", "50", "--stream", "both",
        ]);
        match cli.cmd {
            Some(Cmd::Log {
                names,
                tail,
                follow,
                stream,
            }) => {
                assert_eq!(names, vec!["web", "api"]);
                assert_eq!(tail, 50);
                assert!(follow);
                assert_eq!(stream, "both");
            }
            other => panic!("expected Log, got {other:?}"),
        }
        // At least one name is required.
        assert!(parse_err(&["log"]).contains("required"));
        // An out-of-range stream value is rejected.
        assert!(parse_err(&["log", "web", "--stream", "side"]).contains("invalid value"));
    }

    /// `ps` defaults to the table and `--out` selects json/table; any other
    /// value is a clap error.
    #[test]
    fn ps_out_flag_parses() {
        assert!(matches!(
            parse(&["ps"]).cmd,
            Some(Cmd::Ps {
                all: false,
                ref out
            }) if out == "table"
        ));
        assert!(matches!(
            parse(&["ps", "--out", "json"]).cmd,
            Some(Cmd::Ps { ref out, .. }) if out == "json"
        ));
        assert!(matches!(
            parse(&["ps", "--out", "table"]).cmd,
            Some(Cmd::Ps { ref out, .. }) if out == "table"
        ));
        assert!(matches!(
            parse(&["ps", "--all"]).cmd,
            Some(Cmd::Ps { all: true, .. })
        ));
        assert!(parse_err(&["ps", "--out", "yaml"]).contains("invalid value"));
    }

    /// The five removed verbs are gone: clap answers with an unknown
    /// subcommand (no alias, no migration interception — design D7).
    #[test]
    fn removed_verbs_are_gone() {
        for verb in ["status", "list", "shutdown", "add", "service"] {
            let e = parse_err(&[verb]);
            assert!(
                e.contains("unrecognized subcommand") || e.contains("invalid subcommand"),
                "{verb}: {e}"
            );
        }
        // `compose` parses with the former `add` flag set.
        let cli = parse(&["compose", ".", "--restart", "on-failure", "--priority", "2"]);
        match cli.cmd {
            Some(Cmd::Compose {
                restart, priority, ..
            }) => {
                assert_eq!(restart.as_deref(), Some("on-failure"));
                assert_eq!(priority, Some(2));
            }
            other => panic!("expected Compose, got {other:?}"),
        }
    }

    /// The bare-`daemon` usage error names all four subcommands (exit 2 at
    /// dispatch time).
    #[test]
    fn daemon_usage_error_lists_four_subcommands() {
        let msg = daemon_usage_error(false);
        for sub in ["start", "install", "uninstall", "shutdown"] {
            assert!(msg.contains(sub), "missing {sub}: {msg}");
        }
        assert!(
            !msg.contains("--force --now"),
            "plain usage error carries no unit hint: {msg}"
        );
        // 3.2 upgrade compatibility: the old `daemon --config <path>`
        // ExecStart gets the regeneration hint.
        let old = daemon_usage_error(true);
        for sub in ["start", "install", "uninstall", "shutdown"] {
            assert!(old.contains(sub), "missing {sub}: {old}");
        }
        assert!(
            old.contains("ak daemon install --force --now"),
            "old ExecStart hint must name the regeneration command: {old}"
        );
    }

    /// The old `daemon --config <path>` signature (systemd ExecStart and the
    /// Windows `--service` binPath) is recognized so the usage error can add
    /// the unit-regeneration hint; client subcommands and bare `daemon` never
    /// match.
    #[test]
    fn old_daemon_signature_detection() {
        let s = |xs: &[&str]| -> bool {
            bare_daemon_old_unit_form(&xs.iter().map(|x| x.to_string()).collect::<Vec<_>>())
        };
        // The two legacy entry forms (either flag position, `--config=` too).
        assert!(s(&["daemon", "--config", "/etc/appkeeper/daemon.toml"]));
        assert!(s(&["daemon", "-c", "/etc/appkeeper/daemon.toml"]));
        assert!(s(&["daemon", "--config=/etc/appkeeper/daemon.toml"]));
        assert!(s(&["-c", "/etc/x.toml", "daemon"]));
        assert!(s(&[
            "daemon",
            "--config",
            "/etc/appkeeper/daemon.toml",
            "--service",
            "ak"
        ]));
        // Bare `daemon` (the real usage error) and every subcommand form are
        // not the old signature.
        assert!(!s(&["daemon"]));
        for sub in ["start", "install", "uninstall", "shutdown"] {
            assert!(!s(&["daemon", sub]), "daemon {sub} is not the old form");
        }
        assert!(!s(&["daemon", "start", "--foreground"]));
        assert!(!s(&["ps"]));
        assert!(!s(&[]));
    }

    /// 2.3: the removed daemon `run` hints per form — `--detach` points at
    /// the background entry, the config-only form also at the foreground one
    /// and at the unit regeneration (control-plane spec).
    #[test]
    fn removed_run_hints_point_at_the_daemon_subcommands() {
        let detach = removed_run_hint(true);
        assert!(detach.contains("ak daemon start"), "{detach}");
        assert!(
            !detach.contains("--foreground"),
            "the detach form keeps its hint short: {detach}"
        );
        let config_only = removed_run_hint(false);
        assert!(config_only.contains("ak daemon start"), "{config_only}");
        assert!(
            config_only.contains("ak daemon start --foreground"),
            "{config_only}"
        );
        assert!(
            config_only.contains("ak daemon install --force --now"),
            "the old ExecStart form names the regeneration command: {config_only}"
        );
        // The five removed verbs the new error must NOT mention (design D7).
        for stale in ["ak service install", "ak daemon --detach"] {
            assert!(!config_only.contains(stale), "{stale}: {config_only}");
            assert!(!detach.contains(stale), "{stale}: {detach}");
        }
    }

    /// `compose` no longer carries the deprecated flags; `--restart` is the
    /// single policy flag.
    #[test]
    fn compose_flags_converged_to_restart() {
        let cli = parse(&["compose", ".", "--restart", "on-failure", "--priority", "2"]);
        match cli.cmd {
            Some(Cmd::Compose {
                restart, priority, ..
            }) => {
                assert_eq!(restart.as_deref(), Some("on-failure"));
                assert_eq!(priority, Some(2));
            }
            other => panic!("expected Compose, got {other:?}"),
        }
        for bad in [
            vec!["compose", ".", "--autostart"],
            vec!["compose", ".", "--no-autostart"],
            vec!["compose", ".", "--autorestart", "always"],
        ] {
            assert!(
                parse_err(&bad).contains("unexpected argument"),
                "{bad:?} must be rejected"
            );
        }
        assert!(parse_err(&["compose", ".", "--restart", "never"]).contains("invalid value"));
    }

    /// `start` is a first-class verb again (parallel to stop/restart). The
    /// three take `<app> [<program>]`; the old `--app` flag is rejected.
    #[test]
    fn start_stop_restart_take_app_and_program() {
        match parse(&["start", "demo"]).cmd {
            Some(Cmd::Start { app, program, json }) => {
                assert_eq!(app, "demo");
                assert!(program.is_none() && !json);
            }
            other => panic!("expected Start, got {other:?}"),
        }
        match parse(&["start", "demo", "web", "--json"]).cmd {
            Some(Cmd::Start { app, program, json }) => {
                assert_eq!(app, "demo");
                assert_eq!(program.as_deref(), Some("web"));
                assert!(json);
            }
            other => panic!("expected Start, got {other:?}"),
        }
        match parse(&["stop", "demo", "web"]).cmd {
            Some(Cmd::Stop { app, program }) => {
                assert_eq!((app.as_str(), program.as_deref()), ("demo", Some("web")));
            }
            other => panic!("expected Stop, got {other:?}"),
        }
        match parse(&["restart", "demo"]).cmd {
            Some(Cmd::Restart { app, program }) => {
                assert_eq!(app, "demo");
                assert!(program.is_none());
            }
            other => panic!("expected Restart, got {other:?}"),
        }
        // `--app` is gone from all three (control-plane spec).
        for verb in ["start", "stop", "restart"] {
            let e = parse_err(&[verb, "--app", "demo"]);
            assert!(e.contains("unexpected argument"), "{verb}: {e}");
        }
        // A missing app name is a clap usage error.
        for verb in ["start", "stop", "restart"] {
            assert!(parse_err(&[verb]).contains("required"), "{verb}");
        }
    }

    /// Multi-program log lines carry the `[name] ` prefix; a single program
    /// stays byte-identical (no prefix) — the legacy output contract.
    #[test]
    fn log_line_prefix_only_for_multiple_programs() {
        assert_eq!(format_log_line("web", "hello", false), "hello");
        assert_eq!(format_log_line("web", "hello", true), "[web] hello");
        // Empty lines keep the prefix too (a blank line still belongs to a stream).
        assert_eq!(format_log_line("api", "", true), "[api] ");
    }

    // -- run daemon-first (run-daemon-first section 6) ----------------------

    /// 6.2: the ad-hoc CLI no longer writes app_dir itself — the code path
    /// goes through the daemon endpoint. (The unit-visible proof is that the
    /// old local registration call is gone from `run_adhoc`; this asserts the
    /// source has no `registry::add` in the run path.)
    #[test]
    fn run_adhoc_no_longer_calls_local_registry_add() {
        let src = include_str!("main.rs");
        let body = src
            .split("fn run_adhoc(")
            .nth(1)
            .expect("run_adhoc exists")
            .split("\n/// Print one human-readable progress")
            .next()
            .unwrap();
        assert!(
            !body.contains("registry::add("),
            "run_adhoc must not write the registry locally"
        );
        assert!(
            !body.contains("apply_after_add("),
            "run_adhoc must not pull a daemon up"
        );
        assert!(
            body.contains("adhoc_run("),
            "run_adhoc goes through the daemon endpoint"
        );
        assert!(
            body.contains("EXIT_UNREACHABLE"),
            "run_adhoc exits 3 when the daemon is offline"
        );
        assert!(
            !body.contains("ensure_daemon"),
            "run_adhoc MUST NOT pull a daemon up (background-daemon spec)"
        );
    }

    /// 7.1: `compose --apply` keeps the implicit pull-up (`apply_after_add`),
    /// which is the ONLY remaining caller of `daemonize::ensure_daemon`
    /// outside the explicit `daemon start` entry.
    #[test]
    fn compose_apply_keeps_implicit_pull_up() {
        let src = include_str!("main.rs");
        // The compose branch still routes through apply_after_add.
        let add_branch = src
            .split("if *apply_now {")
            .nth(1)
            .expect("compose --apply branch exists")
            .split("\n        }\n")
            .next()
            .unwrap();
        assert!(
            add_branch.contains("apply_after_add("),
            "compose --apply keeps the implicit pull-up"
        );
        // apply_after_add still calls ensure_daemon (offline pull-up intact).
        let apply_fn = src
            .split("fn apply_after_add(")
            .nth(1)
            .expect("apply_after_add exists")
            .split("\n// -- validate")
            .next()
            .unwrap();
        assert!(
            apply_fn.contains("ensure_daemon("),
            "apply_after_add pulls the daemon up when offline"
        );
    }

    /// 6.3/6.4: the single-program result renders `{name, config_path, pid}`
    /// and the JSON form carries status.
    #[test]
    fn program_result_line_renders_fields() {
        let line = program_result_line(
            "web",
            "/etc/appkeeper/app.d/web.toml",
            &serde_json::json!(1234),
            "started",
        );
        assert!(line.contains("web"), "{line}");
        assert!(line.contains("/etc/appkeeper/app.d/web.toml"), "{line}");
        assert!(line.contains("1234"), "{line}");
        // A null pid renders as `null`, never a panic.
        let line = program_result_line("web", "", &serde_json::Value::Null, "started");
        assert!(line.contains("null"), "{line}");
    }

    /// 6.3/6.4: the fan-out renderer emits one line per program, all-success
    /// exits 0, and the JSON form is an array with the four fields.
    #[test]
    fn fanout_start_render_success_and_json() {
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "config_path": "/d/web.toml", "pid": 11, "result": "program web is starting"},
                {"name": "api", "config_path": "/d/api.toml", "pid": 22, "result": "program api is running"},
            ]
        });
        let (code, out, err) = fanout_start_render(&v, false);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].contains("web") && out[0].contains("/d/web.toml") && out[0].contains("11"));
        assert!(err.is_empty());

        let (code, out, _) = fanout_start_render(&v, true);
        assert_eq!(code, EXIT_OK);
        let arr: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(arr.as_array().unwrap().len(), 2);
        for p in arr.as_array().unwrap() {
            for f in ["name", "config_path", "pid", "status"] {
                assert!(p.get(f).is_some(), "field {f}: {p}");
            }
        }
        assert_eq!(arr[0]["status"], "started");
    }

    /// 6.3: a per-program failure exits non-zero and lists the failures.
    #[test]
    fn fanout_start_render_failure_is_nonzero() {
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "config_path": "/d/web.toml", "pid": 11, "result": "program web is running"},
                {"name": "api", "config_path": null, "pid": null, "result": "error: program api is already fatal"},
            ]
        });
        let (code, out, err) = fanout_start_render(&v, false);
        assert_eq!(code, EXIT_ERROR);
        assert_eq!(out.len(), 2);
        assert!(err.iter().any(|l| l.contains("api")), "{err:?}");
        assert!(out[1].contains("failed"), "{out:?}");
    }

    /// 6.6: progress frames render human-readable lines; the terminal frame
    /// has no phase and yields nothing.
    #[test]
    fn progress_line_covers_phases() {
        assert!(
            progress_line(&serde_json::json!({"phase": "staged", "estimate_secs": 3}))
                .unwrap()
                .contains('3')
        );
        assert!(
            progress_line(&serde_json::json!({"phase": "waiting_startsecs"}))
                .unwrap()
                .contains("startsecs")
        );
        let health =
            progress_line(&serde_json::json!({"phase": "waiting_health", "estimate_secs": 35}))
                .unwrap();
        assert!(health.contains("35"), "{health}");
        assert!(progress_line(&serde_json::json!({"ok": true, "pid": 1})).is_none());
    }

    /// 6.7: the residual decision defaults to refusal when non-interactive,
    /// commits only on an explicit yes, and refuses on anything else.
    #[test]
    fn residual_decision_branches() {
        assert_eq!(
            residual_decision(false, Some("y")),
            ResidualAction::Refuse("non-interactive session defaults to refusing")
        );
        assert_eq!(residual_decision(true, Some("y")), ResidualAction::Commit);
        assert_eq!(
            residual_decision(true, Some("yes\n")),
            ResidualAction::Commit
        );
        assert_eq!(
            residual_decision(true, Some("n")),
            ResidualAction::Refuse("declined by the user")
        );
        assert_eq!(
            residual_decision(true, None),
            ResidualAction::Refuse("declined by the user")
        );
    }

    /// 6.8: a partial failure renders the full config info and exits non-zero.
    #[test]
    fn run_terminal_partial_failure_prints_config() {
        let frame = serde_json::json!({
            "ok": false,
            "partial": true,
            "program": "web",
            "config_path": "/d/web.toml",
            "pid": 9,
            "error": "process started but the registration could not be written",
            "config_text": "[program.web]\ncommand = \"/srv/web\"\n",
        });
        let (code, out, err) = run_terminal_render(&frame, false);
        assert_eq!(code, EXIT_ERROR);
        assert!(out.is_empty());
        let joined = err.join("\n");
        assert!(joined.contains("web"), "{joined}");
        assert!(joined.contains("/d/web.toml"), "{joined}");
        assert!(joined.contains("[program.web]"), "{joined}");
        assert!(joined.contains("command"), "{joined}");
    }

    /// 6.4: a successful terminal frame prints program/config/pid and exits 0;
    /// the JSON form is the frame itself.
    #[test]
    fn run_terminal_success_and_json() {
        let frame = serde_json::json!({
            "ok": true, "program": "web", "config_path": "/d/web.toml", "pid": 42,
        });
        let (code, out, err) = run_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(err.is_empty());
        let joined = out.join("\n");
        assert!(joined.contains("web") && joined.contains("42"), "{out:?}");
        let (code, out, _) = run_terminal_render(&frame, true);
        assert_eq!(code, EXIT_OK);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["pid"], 42);
        assert_eq!(v["name"], "web");
        assert_eq!(v["config_path"], "/d/web.toml");
        assert_eq!(v["status"], "started");
        // A failed JSON frame exits non-zero and carries the reason.
        let (code, out, _) = run_terminal_render(
            &serde_json::json!({"ok": false, "phase": "startup", "error": "exited"}),
            true,
        );
        assert_eq!(code, EXIT_ERROR);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["status"], "failed");
        assert_eq!(v["error"], "exited");
    }

    /// 5.2 / D8: a standalone run product says so, and an auto-advanced name
    /// renders the final/base pair; `--json` adds `standalone`/`auto_named`
    /// without changing the old fields.
    #[test]
    fn run_terminal_standalone_and_auto_named() {
        let frame = serde_json::json!({
            "ok": true, "program": "npx-1", "config_path": "/d/adhoc/npx-1.toml",
            "pid": 5, "standalone": true, "auto_named": true, "base_name": "npx",
        });
        let (code, out, err) = run_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(err.is_empty(), "{err:?}");
        let joined = out.join("\n");
        assert!(
            joined.contains("standalone program npx-1 started"),
            "{joined}"
        );
        assert!(joined.contains("自动命名：npx-1"), "{joined}");
        assert!(joined.contains("基名 npx"), "{joined}");
        let (_, out, _) = run_terminal_render(&frame, true);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["standalone"], true);
        assert_eq!(v["auto_named"], true);
        assert_eq!(v["name"], "npx-1");
        assert_eq!(v["status"], "started");
        // A frame without the new fields stays byte-compatible.
        let plain = serde_json::json!({
            "ok": true, "program": "web", "config_path": "/d/web.toml", "pid": 7,
        });
        let (_, out, _) = run_terminal_render(&plain, false);
        assert_eq!(out[0], "program web started");
        let (_, out, _) = run_terminal_render(&plain, true);
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["standalone"], false);
        assert_eq!(v["auto_named"], false);
    }

    // -- ps (control-plane spec, tasks 4.x) ---------------------------------

    /// 4.3: only the "no daemon there" case degrades `ps --all` to the
    /// registry view. The other two exit-3 classes (permission-denied
    /// endpoint, rejected TCP credential) prove a daemon IS serving, so the
    /// control-plane spec forbids reporting them as the offline degradation.
    #[test]
    fn ps_degradation_is_limited_to_missing_daemon() {
        // The client's marker literals (client.rs keeps them private, and the
        // contract is what the operator actually reads).
        let unreachable =
            anyhow::anyhow!("daemon unreachable (is `ak daemon` active? /tmp/x.sock): not found");
        assert!(ps_degrades_to_registry(true, &unreachable));
        assert!(
            !ps_degrades_to_registry(false, &unreachable),
            "plain `ps` keeps the exit-3 contract"
        );
        assert_eq!(client::exit_code_of(&unreachable), EXIT_UNREACHABLE);

        // Exit 3 but a live daemon: never the offline listing.
        for live in [
            "control endpoint access denied: endpoint /run/appkeeper/0/ak.sock is owned by uid 0",
            "control endpoint rejected the credential (api error 401): a tcp:// control \
             endpoint requires the daemon's `[daemon] auth_token`",
        ] {
            let e = anyhow::anyhow!("{live}");
            assert_eq!(client::exit_code_of(&e), EXIT_UNREACHABLE, "{live}");
            assert!(
                !ps_degrades_to_registry(true, &e),
                "must not degrade: {live}"
            );
        }

        // A caller-fixable control-plane answer is not an offline listing.
        let other = anyhow::anyhow!("api error 500: internal failure");
        assert!(
            !ps_degrades_to_registry(true, &other),
            "a control-plane answer must not become a registry listing"
        );
    }

    /// 4.3: the online `--all` JSON join takes the projection as
    /// authoritative and lists only the apps it does not cover.
    #[test]
    fn projection_apps_collects_distinct_app_names() {
        let v = serde_json::json!({
            "programs": [
                {"app": "demo", "name": "web"},
                {"app": "demo", "name": "worker"},
                {"app": "gateway", "name": "api"},
                {"name": "no-app-field"},
            ]
        });
        let apps = projection_apps(&v);
        assert_eq!(
            apps.iter().cloned().collect::<Vec<_>>(),
            vec!["demo".to_string(), "gateway".to_string()]
        );
        assert!(projection_apps(&serde_json::json!({})).is_empty());
        assert!(projection_apps(&serde_json::json!({"programs": []})).is_empty());
    }
}

// ---------------------------------------------------------------------------
// tests: `compose up` CLI (add-compose-up tasks 4.1/4.2/4.3)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod compose_up_tests {
    use super::*;

    fn parse(argv: &[&str]) -> Cli {
        let mut full = vec!["appkeeper"];
        full.extend_from_slice(argv);
        Cli::try_parse_from(&full).unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"))
    }

    fn up_of(cli: &Cli) -> &ComposeSub {
        match &cli.cmd {
            Some(Cmd::Compose {
                sub: Some(up @ ComposeSub::Up { .. }),
                ..
            }) => up,
            _ => panic!("expected Compose up, got {:?}", cli.cmd),
        }
    }

    /// 4.1: `compose up` parses as the reserved subcommand with `dir` default
    /// `.` and exactly the four flags; the path form keeps working next to it.
    #[test]
    fn compose_up_parses_and_path_form_survives() {
        let cli = parse(&["compose", "up"]);
        match up_of(&cli) {
            ComposeSub::Up {
                dir,
                file,
                name,
                force,
                envs,
                json,
            } => {
                assert_eq!(dir.as_deref(), None, "dir defaults to `.` in dispatch");
                assert!(file.is_none() && name.is_none());
                assert!(!force && !json);
                assert!(envs.is_empty(), "no -e by default");
            }
        }
        // `-e NAME=VALUE` is repeatable and lands in order.
        let cli = parse(&["compose", "up", "-e", "PORT=8080", "-e", "HOST=0.0.0.0"]);
        match up_of(&cli) {
            ComposeSub::Up { envs, .. } => {
                assert_eq!(envs, &["PORT=8080".to_string(), "HOST=0.0.0.0".to_string()]);
            }
        }
        let cli = parse(&["compose", "up", "proj"]);
        match up_of(&cli) {
            ComposeSub::Up { dir, .. } => assert_eq!(dir.as_deref(), Some(Path::new("proj"))),
        }
        let cli = parse(&["compose", "up", "-f", "up/appkeeper.toml", "--name", "x"]);
        match up_of(&cli) {
            ComposeSub::Up { file, name, .. } => {
                assert_eq!(file.as_deref(), Some(Path::new("up/appkeeper.toml")));
                assert_eq!(name.as_deref(), Some("x"));
            }
        }
        let cli = parse(&["compose", "up", "--force", "--json"]);
        assert!(matches!(
            up_of(&cli),
            ComposeSub::Up {
                force: true,
                json: true,
                ..
            }
        ));
        // The path form is untouched: a non-`up` positional stays the scaffold
        // flow, and `--config` rides as a global in both positions.
        let cli = parse(&["compose", "."]);
        assert!(matches!(cli.cmd, Some(Cmd::Compose { sub: None, .. })));
        let cli = parse(&["-c", "/tmp/x.toml", "compose", "up"]);
        assert_eq!(cli.config.as_deref(), Some(Path::new("/tmp/x.toml")));
        assert!(matches!(
            cli.cmd,
            Some(Cmd::Compose {
                sub: Some(ComposeSub::Up { .. }),
                ..
            })
        ));
    }

    /// 4.1: the content-tuning flags are a usage error naming the reason
    /// (the declaration file is the single source of truth). Pure detector:
    /// every tweak flag, the `=` form, and non-`up` compose forms are shaped
    /// right.
    #[test]
    fn compose_up_tweak_flags_rejected_with_reason() {
        let args: Vec<String> = ["compose", "up", "--restart", "always"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(compose_up_tweak_flags(&args), vec!["--restart".to_string()]);
        assert!(compose_up_tweak_error(&compose_up_tweak_flags(&args)).contains("single source"));
        let args: Vec<String> = ["compose", "up", "--priority=5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            compose_up_tweak_flags(&args),
            vec!["--priority".to_string()]
        );
        // Every member of the list is caught.
        for flag in COMPOSE_UP_TWEAK_FLAGS {
            let args: Vec<String> = ["compose", "up", flag, "x"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            assert_eq!(
                compose_up_tweak_flags(&args),
                vec![flag.to_string()],
                "{flag} is refused"
            );
        }
        // Legal flags are not refused.
        let args: Vec<String> = ["compose", "up", "-f", "--restart", "--name", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(
            compose_up_tweak_flags(&args).is_empty(),
            "-f eats its value"
        );
        // The path form is not the up form — its flags stay legal.
        let args: Vec<String> = ["compose", ".", "--restart", "always"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(compose_up_tweak_flags(&args).is_empty());
        let args: Vec<String> = ["compose"].iter().map(|s| s.to_string()).collect();
        assert!(compose_up_tweak_flags(&args).is_empty());
    }

    /// 2.2: `--name` is legal on the `compose up` form (it names the app),
    /// `--desc` is refused (declaration content), and the removed `--id` is
    /// refused with the `--name` hint — wherever they sit.
    #[test]
    fn compose_up_accepts_name_and_refuses_desc_and_id() {
        assert_eq!(EXIT_CONFIG, 2, "the usage-error exit code is 2");
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // `ak compose --name X up` names the app — legal, not dropped.
        assert!(compose_up_flag_error(&args(&["compose", "--name", "X", "up"])).is_none());
        assert!(compose_up_flag_error(&args(&["compose", "up", "--name", "X"])).is_none());
        assert!(compose_up_flag_error(&args(&["compose", "up", "--name=X"])).is_none());
        // `--desc` is content: refused on either side.
        let err = compose_up_flag_error(&args(&["compose", "--desc", "d", "up"])).expect("refused");
        assert!(err.contains("--desc"), "{err}");
        assert_eq!(
            compose_up_identity_flags(&args(&["compose", "--desc", "d", "up"])),
            vec!["--desc".to_string()]
        );
        assert!(compose_up_flag_error(&args(&["compose", "up", "--desc", "d"])).is_some());
        // The removed `--id` carries the migration hint.
        let err = compose_up_flag_error(&args(&["compose", "up", "--id", "x"])).expect("refused");
        assert!(err.contains("--id"), "{err}");
        assert!(err.contains("--name"), "{err}");
        // The path form still takes both (it is not the `up` form).
        assert!(compose_up_flag_error(&args(&["compose", "--name", "X", "."])).is_none());
        assert!(compose_up_flag_error(&args(&["compose", ".", "--desc", "d"])).is_none());
        // Legal `up` flags stay legal, and `-f` keeps eating its value.
        assert!(
            compose_up_flag_error(&args(&["compose", "up", "-f", "d.toml", "--force"])).is_none()
        );
    }

    /// 4.1: the `up` reserved word is documented where the user meets it —
    /// the subcommand's help names the `-f` escape hatch.
    #[test]
    fn compose_up_help_names_reserved_word_hint() {
        let mut cmd = Cli::command();
        let compose = cmd.find_subcommand_mut("compose").expect("compose exists");
        let up = compose.find_subcommand_mut("up").expect("up exists");
        let help = up.render_help().to_string();
        assert!(
            help.contains("`up`") && help.contains("-f up/appkeeper.toml"),
            "the help names the reserved word and the -f form: {help}"
        );
    }

    /// 2.2/3.5: the app name defaults to the declaration directory's name (or
    /// the declared `[app] name`), `--name` overrides, `all` and invalid names
    /// are refused.
    #[test]
    fn compose_up_app_name_rules() {
        let dir = Path::new("/opt/shop");
        assert_eq!(compose_up_app_name(dir, None, None).unwrap(), "shop");
        assert_eq!(
            compose_up_app_name(dir, None, Some("declared".into())).unwrap(),
            "declared"
        );
        assert_eq!(
            compose_up_app_name(dir, Some("other"), None).unwrap(),
            "other"
        );
        let err = compose_up_app_name(dir, Some("all"), None).unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        assert!(err.contains("--name"), "{err}");
        let err = compose_up_app_name(dir, Some("bad name"), None).unwrap_err();
        assert!(err.contains("invalid"), "{err}");
        // A directory named `all` is refused even without --name.
        assert!(compose_up_app_name(Path::new("/srv/all"), None, None).is_err());
        // A declared name pins the identity: a different --name is refused and
        // names both values (zero side effects happen at this stage).
        let err = compose_up_app_name(dir, Some("other"), Some("shop-web".into())).unwrap_err();
        assert!(err.contains("shop-web") && err.contains("other"), "{err}");
    }

    /// 4.1: the declaration lookup names the searched path(s) and never goes
    /// upward; `-f` is exact.
    #[test]
    fn compose_up_declaration_lookup_errors() {
        let tmp = std::env::temp_dir().join(format!("ak-compose-up-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // Empty dir: the error names <dir>/<DECLARATION_FILE>.
        let err = compose_up_declaration_path(Some(&tmp), None).unwrap_err();
        assert!(
            err.contains(&tmp.join(config::DECLARATION_FILE).display().to_string()),
            "{err}"
        );
        assert!(err.contains("does not search parent directories"), "{err}");
        // Not a directory: both paths named.
        let missing = tmp.join("nope");
        let err = compose_up_declaration_path(Some(&missing), None).unwrap_err();
        assert!(err.contains("not a directory"), "{err}");
        // -f: exact, no search, error names the file.
        let err = compose_up_declaration_path(None, Some(&missing)).unwrap_err();
        assert!(err.contains("not found"), "{err}");
        // Found: the candidate path comes back.
        std::fs::write(
            tmp.join(config::DECLARATION_FILE),
            "[program.a]\ncommand = \"/bin/true\"\n",
        )
        .unwrap();
        let found = compose_up_declaration_path(Some(&tmp), None).unwrap();
        assert_eq!(found, tmp.join(config::DECLARATION_FILE));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 4.2/4.3: the post-preview decision. fresh/identical submit; the
    /// confirmation classes need --force or an interactive yes; a decline and
    /// a non-TTY session refuse; external-refused refuses with or without
    /// --force.
    #[test]
    fn compose_up_decision_branches() {
        use UpDecision::*;
        // fresh / identical: no confirmation, the force flag rides along.
        assert_eq!(
            compose_up_decision("fresh", false, false, None),
            Submit(false)
        );
        assert_eq!(
            compose_up_decision("fresh", true, false, None),
            Submit(true)
        );
        assert_eq!(
            compose_up_decision("identical", false, true, Some("n")),
            Submit(false)
        );
        // needs-update: --force is the passthrough yes.
        assert_eq!(
            compose_up_decision("needs-update", true, false, None),
            Submit(true)
        );
        // Interactive yes (any case/whitespace) submits; anything else declines.
        assert_eq!(
            compose_up_decision("needs-update", false, true, Some("y\n")),
            Submit(true)
        );
        assert_eq!(
            compose_up_decision("needs-update", false, true, Some(" YES ")),
            Submit(true)
        );
        assert_eq!(
            compose_up_decision("needs-update", false, true, Some("n")),
            Decline
        );
        assert_eq!(
            compose_up_decision("needs-update", false, true, None),
            Decline
        );
        assert_eq!(
            compose_up_decision("needs-update", false, true, Some("")),
            Decline
        );
        // Non-TTY: refuse even with an answer riding on stdin.
        assert_eq!(
            compose_up_decision("needs-update", false, false, Some("y")),
            RefuseNoTty
        );
        // adhoc-takeover behaves identically.
        assert_eq!(
            compose_up_decision("adhoc-takeover", true, false, None),
            Submit(true)
        );
        assert_eq!(
            compose_up_decision("adhoc-takeover", false, false, None),
            RefuseNoTty
        );
        assert_eq!(
            compose_up_decision("adhoc-takeover", false, true, Some("n")),
            Decline
        );
        // external-refused: never, with or without --force, TTY or not.
        assert_eq!(
            compose_up_decision("external-refused", true, true, Some("y")),
            RefuseExternal
        );
        assert_eq!(
            compose_up_decision("external-refused", false, false, None),
            RefuseExternal
        );
    }

    /// 4.2: the prompt wording distinguishes the takeover branch.
    #[test]
    fn compose_up_prompt_wording() {
        assert!(compose_up_prompt("shop", "needs-update").contains("overwrite"));
        assert!(compose_up_prompt("shop", "adhoc-takeover").contains("adopt"));
        assert!(compose_up_prompt("shop", "needs-update").ends_with("[y/N] "));
    }

    /// 4.3: the terminal frame rendering — the no-op prints the unchanged
    /// hint with exit 0, failures exit non-zero with the phase and program,
    /// and skipped programs surface as notes.
    #[test]
    fn compose_up_terminal_render_codes() {
        // identical + all running: exit 0, the human line says unchanged.
        let frame = serde_json::json!({
            "ok": true, "app": "shop", "config_path": "/d/shop.toml",
            "unchanged": true, "identical": true, "programs": [], "skipped": []
        });
        let (code, out, err) = up_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(out[0].contains("unchanged"), "{out:?}");
        assert!(err.is_empty());
        // json mode: no extra output (the stream already passed through).
        let (code, out, err) = up_terminal_render(&frame, true);
        assert_eq!(code, EXIT_OK);
        assert!(out.is_empty() && err.is_empty());
        // identical + pulled up: converged, record untouched.
        let frame = serde_json::json!({
            "ok": true, "app": "shop", "config_path": "/d/shop.toml",
            "unchanged": false, "identical": true,
            "programs": [{"program": "web", "pid": 7}], "skipped": []
        });
        let (code, out, _) = up_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(out[0].contains("converged"), "{out:?}");
        assert!(out.iter().any(|l| l.contains("web") && l.contains("7")));
        // fresh success: registered + config path.
        let frame = serde_json::json!({
            "ok": true, "app": "shop", "config_path": "/d/shop.toml",
            "unchanged": false, "identical": false,
            "programs": [{"program": "web", "pid": 7}],
            "skipped": [{"program": "opt", "reason": "user stop record kept it stopped"}]
        });
        let (code, out, _) = up_terminal_render(&frame, false);
        assert_eq!(code, EXIT_OK);
        assert!(out[0].contains("registered"), "{out:?}");
        assert!(out.iter().any(|l| l.contains("/d/shop.toml")));
        assert!(
            out.iter()
                .any(|l| l.contains("opt skipped") && l.contains("user stop record")),
            "the skip note carries the reason: {out:?}"
        );
        // Startup failure: non-zero, the message names the phase and program.
        let frame = serde_json::json!({
            "ok": false, "phase": "startsecs", "program": "bad", "error": "exited 1"
        });
        let (code, out, err) = up_terminal_render(&frame, false);
        assert_ne!(code, EXIT_OK);
        assert!(out.is_empty());
        assert!(
            err[0].contains("startsecs") && err[0].contains("bad"),
            "{err:?}"
        );
        // json failure: code only.
        let (code, out, err) = up_terminal_render(&frame, true);
        assert_ne!(code, EXIT_OK);
        assert!(out.is_empty() && err.is_empty());
    }

    /// 4.2: the request body carries the declaration CONTENT, the base dir
    /// and the caller's PATH — never a file path (control-plane spec).
    #[test]
    fn compose_up_body_shape() {
        let body = compose_up_body(
            "shop",
            "CONTENT",
            Path::new("/opt/shop"),
            true,
            &Default::default(),
        );
        assert_eq!(body["name"], "shop");
        assert_eq!(body["content"], "CONTENT");
        assert_eq!(body["base_dir"], "/opt/shop");
        assert_eq!(body["force"], true);
        // PATH resolution rides along when the environment provides it.
        assert!(body["caller_path"].is_null() || body["caller_path"].is_string());
    }
}

// ---------------------------------------------------------------------------
// tests: `ak dev` CLI (add-foreground-run tasks 1.2/4.5)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod dev_cli_tests {
    use super::*;

    fn parse(argv: &[&str]) -> Cli {
        let mut full = vec!["appkeeper"];
        full.extend_from_slice(argv);
        Cli::try_parse_from(&full).unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"))
    }

    fn parse_err(argv: &[&str]) -> clap::error::Error {
        let mut full = vec!["appkeeper"];
        full.extend_from_slice(argv);
        Cli::try_parse_from(&full).expect_err(&format!("{argv:?} must be rejected"))
    }

    /// `dev` takes only `dir` (default `.`), `-f/--file`, repeatable
    /// `-e/--env`, repeatable `-v/--verbose` and the two orthogonal console
    /// flags; the global `-c` still rides.
    #[test]
    fn dev_parses_only_its_own_inputs() {
        let cli = parse(&["dev"]);
        match cli.cmd {
            Some(Cmd::Dev {
                ref dir,
                ref file,
                ref envs,
                verbose,
                no_webui,
                no_open,
            }) => {
                assert_eq!(dir, Path::new("."));
                assert!(file.is_none());
                assert!(envs.is_empty());
                assert_eq!(verbose, 0);
                assert!(!no_webui, "the console is on by default");
                assert!(!no_open, "the browser open is on by default");
            }
            other => panic!("expected Dev, got {other:?}"),
        }
        let cli = parse(&[
            "dev", "proj", "-f", "dev.toml", "-e", "A=B", "-e", "C=D", "-vv",
        ]);
        match cli.cmd {
            Some(Cmd::Dev {
                ref dir,
                ref file,
                ref envs,
                verbose,
                ..
            }) => {
                assert_eq!(dir, Path::new("proj"));
                assert_eq!(file.as_deref(), Some(Path::new("dev.toml")));
                assert_eq!(envs, &["A=B".to_string(), "C=D".to_string()]);
                assert_eq!(verbose, 2);
            }
            other => panic!("expected Dev, got {other:?}"),
        }
        let cli = parse(&["dev", "-v", "--verbose", "-v"]);
        match cli.cmd {
            Some(Cmd::Dev { verbose, .. }) => assert_eq!(verbose, 3),
            other => panic!("expected Dev, got {other:?}"),
        }
        let cli = parse(&["-c", "/tmp/x.toml", "dev"]);
        assert_eq!(cli.config.as_deref(), Some(Path::new("/tmp/x.toml")));
        assert!(matches!(cli.cmd, Some(Cmd::Dev { .. })));
    }

    /// The two console flags are orthogonal, both default off, and neither
    /// conflicts with the declaration inputs (task 6.4).
    #[test]
    fn dev_console_flags_are_orthogonal() {
        for (argv, want_webui, want_open) in [
            (vec!["dev"], true, true),
            (vec!["dev", "--no-open"], true, false),
            (vec!["dev", "--no-webui"], false, true),
            (vec!["dev", "--no-webui", "--no-open"], false, false),
        ] {
            match parse(&argv).cmd {
                Some(Cmd::Dev {
                    no_webui, no_open, ..
                }) => {
                    assert_eq!(no_webui, !want_webui, "{argv:?}");
                    assert_eq!(no_open, !want_open, "{argv:?}");
                }
                other => panic!("expected Dev, got {other:?}"),
            }
        }
        // Short form of the declaration inputs still rides next to them.
        match parse(&["dev", "-f", "x.toml", "--no-open", "-v"]).cmd {
            Some(Cmd::Dev {
                ref file,
                verbose,
                no_webui,
                no_open,
                ..
            }) => {
                assert_eq!(file.as_deref(), Some(Path::new("x.toml")));
                assert_eq!(verbose, 1);
                assert!(!no_webui && no_open);
            }
            other => panic!("expected Dev, got {other:?}"),
        }
    }

    /// Content/registration flags are unknown arguments (clap usage error,
    /// exit 2) — the declaration is the only content source of truth.
    #[test]
    fn dev_refuses_content_and_registration_flags() {
        for argv in [
            &["dev", "--restart", "always"][..],
            &["dev", "--name", "web"][..],
            &["dev", "--desc", "web"][..],
            &["dev", "--id", "web"][..],
            &["dev", "--priority", "1"][..],
            &["dev", "--force"][..],
            &["dev", "--json"][..],
        ] {
            let err = parse_err(argv);
            assert_eq!(err.exit_code(), 2, "{argv:?}");
            let text = err.to_string();
            assert!(
                text.contains("unexpected argument") || text.contains("unexpected"),
                "{argv:?}: {text}"
            );
        }
    }

    /// The help's first sentence states the semantics and contrasts with
    /// `compose up`; the examples list `ak dev`.
    #[test]
    fn dev_help_states_the_contract() {
        let mut cmd = Cli::command();
        let dev = cmd.find_subcommand_mut("dev").expect("dev subcommand");
        let about = dev.get_about().map(|s| s.to_string()).unwrap_or_default();
        assert!(
            about.contains("in this terminal") && about.contains("current user"),
            "{about}"
        );
        assert!(about.contains("no daemon"), "{about}");
        assert!(about.contains("compose up"), "{about}");
        let help = dev.render_long_help().to_string();
        assert!(help.contains("restart = \"no\""), "{help}");
        // The console contract is documented in the same help block.
        assert!(help.contains("--no-webui"), "{help}");
        assert!(help.contains("--no-open"), "{help}");
        assert!(help.contains("token="), "{help}");
        // The terminal/pipe shape, the log.file switch and tree semantics are
        // documented in the help.
        assert!(
            help.contains("stdin and stdout") && help.contains("pty"),
            "the help states the single-program terminal shape: {help}"
        );
        assert!(
            help.contains("only disables the console") && !help.contains("still detects a TTY"),
            "the help states --no-webui does not change the shape: {help}"
        );
        assert!(
            help.contains("log.file = false")
                && help.contains("log.file = true")
                && help.contains(".appkeeper/logs")
                && help.contains("log.max_size"),
            "the help states the log.file switch and project log directory: {help}"
        );
        assert!(
            help.contains("process group")
                && help.contains("stop_timeout")
                && help.contains("SIGINT/SIGQUIT")
                && help.contains("exits 130"),
            "the help states the tree stop and signal semantics: {help}"
        );
        let top = Cli::command().render_help().to_string();
        assert!(top.contains("ak dev"), "the example list names `ak dev`");
    }
}
