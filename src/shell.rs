//! Interactive shell client (`appkeeper shell`) — a pure client over the
//! control-plane API, mirroring the supervisorctl workflow. The daemon is
//! untouched: every command reuses `client::Client` and the shared exit-code
//! contract. The `open` verb consumes the control plane's console status
//! (`GET /v1/webui`) and shares the URL/probe/browser plumbing with
//! `ak webui` (see [`crate::webui_open`]); enabling the console itself is a
//! daemon config concern (`[webui]` section + `ak config --reload`).

use std::io::Write;

use anyhow::{Context, Result, bail};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::client::{self, Client};
use crate::target::Target;

/// One parsed shell line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ShellCmd {
    Ps,
    Start(Target),
    Stop(Target),
    Restart(Target),
    Action {
        program: String,
        name: String,
    },
    Signal {
        program: String,
        signal: String,
    },
    Pid(String),
    Log {
        name: String,
        follow: bool,
        tail: usize,
        stream: String,
    },
    Pending,
    Apply {
        app: Option<String>,
        program: Option<String>,
        restart: bool,
    },
    /// `remove <target>`: the daemon-executed atomic removal
    /// (guard-remove-until-stopped); never touches the registry locally.
    /// A bare token is a standalone program, `<app>/all` a whole app.
    Remove(String),
    Shutdown,
    Open,
    Help,
    Exit,
}

/// Parse one shell line. `None` = blank line (ignore in the REPL).
pub(crate) fn parse_line(line: &str) -> Result<Option<ShellCmd>> {
    let words = shell_words(line);
    let Some((head, args)) = words.split_first() else {
        return Ok(None);
    };
    let cmd = match head.as_str() {
        "ps" => ShellCmd::Ps,
        "start" => parse_target("start", args).map(ShellCmd::Start)?,
        "stop" => parse_target("stop", args).map(ShellCmd::Stop)?,
        "restart" => parse_target("restart", args).map(ShellCmd::Restart)?,
        "action" => parse_two_args("action", args, "action <program> <action>")
            .map(|(program, name)| ShellCmd::Action { program, name })?,
        "signal" => parse_two_args("signal", args, "signal <program> <SIGNAL>")
            .map(|(program, signal)| ShellCmd::Signal { program, signal })?,
        "pid" => ShellCmd::Pid(one_arg(head, args)?),
        "log" => parse_log(args)?,
        "pending" => ShellCmd::Pending,
        "apply" => parse_apply(args)?,
        "remove" => {
            // Validate the unified target grammar up front (usage errors stay
            // in the shell); routing happens in `execute`.
            let token = one_arg(head, args)?;
            crate::target::parse(&token, None).map_err(|e| anyhow::anyhow!("{e}"))?;
            ShellCmd::Remove(token)
        }
        "shutdown" => ShellCmd::Shutdown,
        "open" => ShellCmd::Open,
        "help" | "?" => ShellCmd::Help,
        "exit" | "quit" | "q" => ShellCmd::Exit,
        other => bail!("unknown command {other:?}{}", similar_hint(other)),
    };
    Ok(Some(cmd))
}

/// Parse `<app> [<program>]` for start/stop/restart (the same range syntax as
/// the single-shot CLI verbs).
fn parse_target(cmd: &str, args: &[String]) -> Result<Target> {
    let mut positional: Vec<String> = Vec::new();
    for a in args {
        if a.starts_with('-') {
            bail!("unknown {cmd} flag {a:?}");
        }
        positional.push(a.clone());
    }
    match positional.as_slice() {
        [one] => crate::target::parse(one, None).map_err(|e| anyhow::anyhow!("{e}")),
        [app, program] => {
            crate::target::parse(app, Some(program)).map_err(|e| anyhow::anyhow!("{e}"))
        }
        [] => bail!("{cmd} needs a target: {cmd} <program> | <app>/<program> | <app>/all"),
        _ => bail!("{cmd} takes at most two positional args: <program> | <app> <program>"),
    }
}

/// Parse exactly two positional arguments (`action`/`signal` verbs).
fn parse_two_args(cmd: &str, args: &[String], usage: &str) -> Result<(String, String)> {
    match args {
        [a, b] => Ok((a.clone(), b.clone())),
        _ => bail!("{cmd} takes exactly two arguments: {usage}"),
    }
}

/// Parse `apply [<target>] [--restart]` with the unified target grammar
/// (add-standalone-programs D6): no target = all pending, `<program>` = that
/// program, `<app>/<program>` = one app program, `<app>/all` = the whole app.
fn parse_apply(args: &[String]) -> Result<ShellCmd> {
    let mut restart = false;
    let mut positional: Vec<String> = Vec::new();
    for a in args {
        if a == "--restart" {
            restart = true;
        } else if a.starts_with('-') {
            bail!("unknown flag {a:?} (only --restart is supported)");
        } else {
            positional.push(a.clone());
        }
    }
    let (app, program) = match positional.as_slice() {
        [] => (None, None),
        [one] => match crate::target::parse(one, None) {
            Ok(Target::Program(p)) => (None, Some(p)),
            Ok(Target::AppProgram { app, program }) => (Some(app), Some(program)),
            Ok(Target::AppAll(app)) => (Some(app), None),
            Err(e) => bail!("{e}"),
        },
        [app, program] => match crate::target::parse(app, Some(program)) {
            Ok(Target::AppProgram { app, program }) => (Some(app), Some(program)),
            Ok(_) => unreachable!("a two-positional target is always <app> <program>"),
            Err(e) => bail!("{e}"),
        },
        _ => bail!("apply takes at most one target: <program> | <app>/<program> | <app>/all"),
    };
    Ok(ShellCmd::Apply {
        app,
        program,
        restart,
    })
}

/// Split on whitespace, honoring double/single quotes (enough for
/// `shell -e "log web --tail 5"`).
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for ch in line.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, c) if c == '\'' || c == '"' => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started || !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn one_arg(cmd: &str, args: &[String]) -> Result<String> {
    match args {
        [name] => Ok(name.clone()),
        [] => bail!("{cmd} needs a program name"),
        _ => bail!("{cmd} takes exactly one program name"),
    }
}

fn parse_log(args: &[String]) -> Result<ShellCmd> {
    let mut name: Option<String> = None;
    let mut follow = false;
    let mut tail: Option<usize> = None;
    let mut stream = "out".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-f" | "--follow" => follow = true,
            "--tail" => {
                i += 1;
                tail = Some(
                    args.get(i)
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| anyhow::anyhow!("--tail needs a number"))?,
                );
            }
            "--stream" => {
                i += 1;
                stream = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("--stream needs out|err"))?;
                if stream != "out" && stream != "err" {
                    bail!("--stream must be out|err");
                }
            }
            other if other.starts_with('-') => bail!("unknown log flag {other:?}"),
            other => {
                if name.is_some() {
                    bail!("log takes exactly one program name");
                }
                name = Some(other.to_string());
            }
        }
        i += 1;
    }
    Ok(ShellCmd::Log {
        name: name.ok_or_else(|| anyhow::anyhow!("log needs a program name"))?,
        follow,
        tail: tail.unwrap_or(20),
        stream,
    })
}

/// Naive "did you mean" for the unknown-command hint. The word list mirrors
/// the CLI vocabulary (`start|stop|restart|ps`, no `reload`, no `status`).
fn similar_hint(input: &str) -> String {
    const COMMANDS: [&str; 14] = [
        "ps", "start", "stop", "restart", "action", "signal", "pid", "log", "pending", "apply",
        "remove", "shutdown", "open", "help",
    ];
    let input = input.to_lowercase();
    let mut words: Vec<&'static str> = Vec::new();
    // The retired words keep a route to their successor, including near-miss
    // typos: `status`/`st` → `ps`, `reload` → `pending`/`apply`
    // (shell-client spec).
    if input == "st" || levenshtein(&input, "status") <= 2 {
        words.push("ps");
    }
    if levenshtein(&input, "reload") <= 2 {
        words.extend(["pending", "apply"]);
    }
    if levenshtein(&input, "run") <= 1 {
        words.push("start");
    }
    for c in COMMANDS {
        // cheap similarity: shared prefix or edit distance <= 2 on short words
        if !words.contains(&c)
            && c.starts_with(input.chars().next().unwrap_or_default())
            && levenshtein(&input, c) <= 2
        {
            words.push(c);
        }
    }
    match words.as_slice() {
        [] => String::new(),
        [one] => format!(" (did you mean {one}?)"),
        many => format!(" (did you mean one of: {}?)", many.join(", ")),
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

pub(crate) const HELP_TEXT: &str = "\
Built-in commands:
  ps                                  list all programs (app, state, pid, restarts, pending)
  start|stop|restart <target>         control a program or a whole app
                                      <target> = <program> | <app>/<program> | <app>/all
                                      (a single token is a program; `all` alone is
                                      reserved — a whole app is `<app>/all`)
  action <program> <action>           run a custom action (prints its output tail;
                                      -e mode exits with the action's exit code)
  signal <program> <SIGNAL>           send a whitelist signal to the program's
                                      child (TERM INT HUP QUIT USR1 USR2; unix only)
  pid <program>                       print a program's pid
  log <program> [-f] [--tail N] [--stream out|err]
                                      view program logs
  pending                             show pending (detected but not applied) changes
  apply [<target>] [--restart]        apply pending changes; no target = everything;
                                      <program> | <app>/<program> | <app>/all;
                                      --restart restarts unchanged programs too
                                      (user-stopped ones stay stopped)
  remove <target>                     unregister a standalone program (`<program>`)
                                      or a whole app (`<app>/all`) immediately (no
                                      apply needed); a program of an app cannot be
                                      removed on its own; refused while any of its
                                      programs is running/starting/stopping/backoff —
                                      run `stop <target>` first
  shutdown                            stop all programs and exit the daemon
  open                                open the web console in the system browser
  help (or ?)                         show this help
  exit (or quit)                      leave the shell";

/// Exit-code carrier for `-e` single-command mode: an action's own exit code
/// passes through the shell exactly like `appkeeper action` would. Implements
/// StdError so it can ride in an `anyhow::Error` and be downcast later.
#[derive(Debug)]
struct ActionExit(i32);

impl std::fmt::Display for ActionExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "action exit code {}", self.0)
    }
}

impl std::error::Error for ActionExit {}

/// Outcome of one executed command: keep looping or leave the shell.
#[derive(Debug, PartialEq)]
enum Outcome {
    Continue,
    Exit,
}

/// Entry: REPL, or a single command via `-e`.
pub(crate) fn run(config_path: &std::path::Path, single: Option<&str>) -> Result<()> {
    let config = client::load_config(config_path)?;
    let c = Client::from_config(&config);

    if let Some(line) = single {
        let cmd = parse_line(line).context("invalid command")?;
        match cmd {
            None => Ok(()),
            Some(c2) => match execute(&c, &c2) {
                Ok(Outcome::Continue) => Ok(()),
                Ok(Outcome::Exit) => Ok(()),
                Err(e) => {
                    // The message is the only trace of what the control
                    // plane answered — never exit silently.
                    eprintln!("ak: error: {e:#}");
                    let code = e
                        .downcast_ref::<ActionExit>()
                        .map(|a| a.0)
                        .unwrap_or_else(|| client::exit_code_of(&e));
                    std::process::exit(code);
                }
            },
        }
    } else {
        repl(&c)
    }
}

/// Read-eval-print loop. rustyline provides line editing/history on a TTY and
/// degrades to plain line reads when stdin is not one.
fn repl(c: &Client) -> Result<()> {
    let mut rl = rustyline::DefaultEditor::new().context("cannot init line editor")?;
    let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin());
    if interactive {
        println!("appkeeper shell — type `help` for commands, `exit` to leave.");
    }
    loop {
        let readline = rl.readline("appkeeper> ");
        let line = match readline {
            Ok(line) => line,
            Err(rustyline::error::ReadlineError::Interrupted) => continue,
            Err(rustyline::error::ReadlineError::Eof) => break,
            Err(e) => return Err(e.into()),
        };
        match parse_line(&line) {
            Ok(None) => continue,
            Ok(Some(cmd)) => {
                if interactive {
                    rl.add_history_entry(line.trim())?;
                }
                match execute(c, &cmd) {
                    Ok(Outcome::Continue) => {}
                    Ok(Outcome::Exit) => break,
                    // Per the CLI contract the shell stays alive on command
                    // errors; only the `-e` mode maps them to exit codes.
                    Err(e) => eprintln!("ak: error: {e:#}"),
                }
            }
            Err(e) => eprintln!("ak: {e:#}"),
        }
    }
    Ok(())
}

/// Execute one parsed command against the control-plane client.
fn execute(c: &Client, cmd: &ShellCmd) -> Result<Outcome> {
    match cmd {
        ShellCmd::Ps => print_status(c).map(|_| Outcome::Continue),
        ShellCmd::Start(t) => run_target(c, t, "start"),
        ShellCmd::Stop(t) => run_target(c, t, "stop"),
        ShellCmd::Restart(t) => run_target(c, t, "restart"),
        ShellCmd::Action { program, name } => run_custom_action(c, program, name),
        ShellCmd::Signal { program, signal } => {
            let v = c.signal(program, signal)?;
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("delivered")
            );
            Ok(Outcome::Continue)
        }
        ShellCmd::Pid(name) => {
            let v = c.program(name)?;
            match v.get("pid") {
                Some(pid) if !pid.is_null() => println!("{pid}"),
                _ => println!("not running"),
            }
            Ok(Outcome::Continue)
        }
        ShellCmd::Log {
            name,
            follow,
            tail,
            stream,
        } => {
            if *follow {
                c.log_follow(name, stream)?;
            } else {
                for line in c.log_tail(name, stream, *tail)? {
                    println!("{line}");
                }
            }
            Ok(Outcome::Continue)
        }
        ShellCmd::Pending => {
            let v = c.pending()?;
            let programs = v
                .get("programs")
                .and_then(|p| p.as_array())
                .cloned()
                .unwrap_or_default();
            if programs.is_empty() {
                println!("no pending changes");
            } else {
                println!("pending changes ({}):", programs.len());
                for p in programs {
                    let app = p.get("app").and_then(|x| x.as_str()).unwrap_or("?");
                    let prog = p.get("program").and_then(|x| x.as_str()).unwrap_or("?");
                    let state = if p.get("running").and_then(|x| x.as_bool()).unwrap_or(false) {
                        "running"
                    } else {
                        "stopped"
                    };
                    println!("  {app}.{prog} [{state}] config changed");
                }
            }
            for key in ["apps_added", "apps_removed", "daemon_hints", "errors"] {
                if let Some(list) = v.get(key).and_then(|x| x.as_array()) {
                    for item in list {
                        println!("  {}", item.as_str().unwrap_or_default());
                    }
                }
            }
            Ok(Outcome::Continue)
        }
        ShellCmd::Apply {
            app,
            program,
            restart,
        } => {
            let v = c.apply(app.as_deref(), program.as_deref(), *restart)?;
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("applied")
            );
            Ok(Outcome::Continue)
        }
        ShellCmd::Remove(target) => {
            // Unified target grammar (D6): a bare name is a standalone
            // program, `<app>/all` a whole app. An app-internal program can
            // only be removed by editing its compose declaration.
            let (standalone, name) = match crate::target::parse(target, None) {
                Ok(Target::Program(p)) => (true, p),
                Ok(Target::AppAll(a)) => (false, a),
                Ok(Target::AppProgram { .. }) => bail!(
                    "a program of an app cannot be removed on its own; edit the \
                     compose declaration and run `apply`, or remove the whole app \
                     with `{target}/all`"
                ),
                Err(e) => bail!("{e}"),
            };
            // The control plane owns the guard and the message (it names the
            // blocking programs and the `stop <target>` remedy on 409).
            let v = if standalone {
                c.remove_program(&name)?
            } else {
                c.remove_app(&name)?
            };
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("removed")
            );
            Ok(Outcome::Continue)
        }
        ShellCmd::Shutdown => {
            let v = c.shutdown()?;
            println!(
                "{}",
                v.get("result")
                    .and_then(|r| r.as_str())
                    .unwrap_or("shutting down")
            );
            Ok(Outcome::Continue)
        }
        ShellCmd::Open => open_webui(c).map(|_| Outcome::Continue),
        ShellCmd::Help => {
            println!("{HELP_TEXT}");
            Ok(Outcome::Continue)
        }
        ShellCmd::Exit => Ok(Outcome::Exit),
    }
}

fn print_action(c: &Client, name: &str, action: &str) -> Result<Outcome> {
    let v = c.action(name, action)?;
    println!(
        "{}",
        v.get("result").and_then(|r| r.as_str()).unwrap_or("done")
    );
    Ok(Outcome::Continue)
}

/// start/stop/restart against a whole app (`<app>/all`, server-side fan-out)
/// or one program (bare `<program>` or `<app>/<program>`; the latter is
/// ownership-checked here since the program endpoints are name-addressed).
/// A single token never fans out implicitly (add-standalone-programs D6).
fn run_target(c: &Client, t: &Target, verb: &str) -> Result<Outcome> {
    match t {
        Target::Program(program) => match print_action(c, program, verb) {
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                // A bare token is a program; if it only names an app the fix
                // is `<app>/all` (D6). The CLI prints the same hint.
                crate::eprint_app_all_hint(program, &e);
                Err(e)
            }
        },
        Target::AppProgram { app, program } => {
            let info = c.program(program)?;
            let owner = info.get("app").and_then(|a| a.as_str()).unwrap_or("");
            if owner != app {
                bail!("program {program:?} does not belong to app {app:?} (its app is {owner:?})");
            }
            print_action(c, program, verb)
        }
        Target::AppAll(app) => {
            let v = c.app_action(app, verb)?;
            println!(
                "{}",
                v.get("result").and_then(|r| r.as_str()).unwrap_or("done")
            );
            Ok(Outcome::Continue)
        }
    }
}

/// `action <program> <action>`: print the output tail, keep the same
/// success/failure semantics as `appkeeper action` (non-zero exit → error;
/// in `-e` mode the action's own exit code leaves the shell via ActionExit).
fn run_custom_action(c: &Client, program: &str, name: &str) -> Result<Outcome> {
    let v = c.custom_action(program, name)?;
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
        return Err(anyhow::Error::new(ActionExit(1)).context(format!(
            "action {program}.{name} timed out (process tree killed)"
        )));
    }
    match v.get("exit_code").and_then(|e| e.as_i64()) {
        Some(0) | None => Ok(Outcome::Continue),
        Some(code) => Err(anyhow::Error::new(ActionExit(code.clamp(1, 255) as i32))
            .context(format!("action {program}.{name} exited with code {code}"))),
    }
}

/// Aligned status table: name / app / state / pid / restarts / unhealthy /
/// pending. Shared by the shell's `ps` built-in (shell-client spec) and by
/// `ak ps`, which adds the registry columns (see [`render_ps_table`]).
pub(crate) fn print_status(c: &Client) -> Result<()> {
    let v = c.status()?;
    print!("{}", render_status_table(&v));
    let _ = std::io::stdout().flush();
    Ok(())
}

/// One registered app as the CLI sees it locally (`registry::list`): the
/// name, the config object the registration record points at, the
/// description and the registration origin (add-compose-up task 1.5: 顶层
/// 记录为 compose，`adhoc/` 记录为 run — display only). Used by `ps --all`
/// (join with the projection / offline degradation listing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryRow {
    pub name: String,
    /// `[app] name` display label, when declared (metadata only).
    pub display_name: Option<String>,
    /// The config object the registration record points at (link target).
    pub path: String,
    pub description: Option<String>,
    /// Registration origin derived from the record's location (compose/run).
    pub origin: crate::registry::Origin,
}

/// One rendered status row. The projection feeds the first six fields; the
/// pending marker comes from `StatusDoc.pending`; config/description come
/// from the projection and the local registry (`ak ps`); the origin marker
/// joins from the registry by app name (`ak ps --all` only).
#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusRow {
    name: String,
    app: String,
    /// Display label of the owning app (`app_name` in the projection); `None`
    /// for standalone programs and apps without a declared `[app] name`.
    display_name: Option<String>,
    state: String,
    pid: String,
    restarts: String,
    unhealthy: String,
    pending: String,
    config: String,
    description: String,
    /// The registration origin marker ("compose"/"run"); "-" when the local
    /// registry has no row for the app. Rendered by `ps --all` only.
    origin: String,
}

const PS_HEADER: [&str; 9] = [
    "NAME",
    "APP",
    "STATE",
    "PID",
    "RESTARTS",
    "UNHEALTHY",
    "PENDING",
    "CONFIG",
    "DESCRIPTION",
];

/// `ps --all` appends the registry ORIGIN marker (add-compose-up task 1.5:
/// the marker is a registry-layer fact, never a status projection field).
const PS_ALL_HEADER: [&str; 10] = [
    "NAME",
    "APP",
    "STATE",
    "PID",
    "RESTARTS",
    "UNHEALTHY",
    "PENDING",
    "CONFIG",
    "DESCRIPTION",
    "ORIGIN",
];

/// Which column set a table renders: the shell's status prefix, the full `ps`
/// set, or `ps --all` (which adds the ORIGIN marker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsColumns {
    Shell,
    Status,
    All,
}

/// The shell table columns (the shared prefix of [`PS_HEADER`]).
const STATUS_WIDTH: usize = 7;

/// Pending-change view lifted from the `StatusDoc.pending` projection: the
/// per-program markers plus the tail summary lines.
#[derive(Debug, Default, Clone)]
struct PendingView {
    /// `(app, program)` pairs with an unapplied change.
    programs: std::collections::BTreeSet<(String, String)>,
    apps_added: std::collections::BTreeSet<String>,
    summary: Vec<String>,
}

impl PendingView {
    fn from_status(v: &serde_json::Value) -> Self {
        let Some(p) = v.get("pending") else {
            return Self::default();
        };
        let programs: std::collections::BTreeSet<(String, String)> = p
            .get("programs")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| {
                        let app = e.get("app").and_then(|x| x.as_str())?;
                        let program = e.get("program").and_then(|x| x.as_str())?;
                        Some((app.to_string(), program.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let apps_added: std::collections::BTreeSet<String> = p
            .get("apps_added")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let mut summary = Vec::new();
        for a in &apps_added {
            summary.push(format!("pending: app[{a}] registered (new)"));
        }
        for key in ["apps_removed", "daemon_hints", "errors"] {
            if let Some(list) = p.get(key).and_then(|x| x.as_array()) {
                for item in list {
                    if let Some(text) = item.as_str() {
                        summary.push(format!("pending: {text}"));
                    }
                }
            }
        }
        if !programs.is_empty() || !summary.is_empty() {
            summary.push("pending: run `ak apply` to apply".to_string());
        }
        Self {
            programs,
            apps_added,
            summary,
        }
    }

    /// The PENDING cell of one program row: a short marker (`changed`) when
    /// the disk definition differs, empty otherwise.
    fn marker(&self, app: &str, program: &str) -> String {
        if self
            .programs
            .contains(&(app.to_string(), program.to_string()))
        {
            "changed".to_string()
        } else {
            String::new()
        }
    }
}

/// Projection rows expanded to the full `ps` column set (no PENDING yet).
fn program_rows(
    v: &serde_json::Value,
    descriptions: &std::collections::BTreeMap<String, String>,
) -> Vec<StatusRow> {
    v.get("programs")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .map(|p| {
                    let app = str_field(p, "app");
                    StatusRow {
                        name: str_field(p, "name"),
                        app: app.clone(),
                        display_name: p
                            .get("app_name")
                            .and_then(|x| x.as_str())
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                        state: str_field(p, "state"),
                        pid: match p.get("pid") {
                            Some(x) if !x.is_null() => x.to_string(),
                            _ => "-".into(),
                        },
                        restarts: p
                            .get("total_exits")
                            .and_then(|x| x.as_u64())
                            .map(|x| x.to_string())
                            .unwrap_or_else(|| "0".into()),
                        unhealthy: if p
                            .get("unhealthy")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false)
                        {
                            "yes".into()
                        } else {
                            "-".into()
                        },
                        pending: String::new(),
                        config: p
                            .get("config_path")
                            .and_then(|x| x.as_str())
                            .map(String::from)
                            .unwrap_or_else(|| "-".into()),
                        description: description_cell(
                            p.get("description")
                                .and_then(|x| x.as_str())
                                .filter(|d| !d.is_empty())
                                .or_else(|| {
                                    descriptions
                                        .get(&app)
                                        .map(String::as_str)
                                        .filter(|d| !d.is_empty())
                                }),
                        ),
                        origin: "-".into(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Fill each row's PENDING marker from the projection's pending set.
fn mark_pending(rows: &mut [StatusRow], pending: &PendingView) {
    for row in rows.iter_mut() {
        row.pending = pending.marker(&row.app, &row.name);
    }
}

/// Pure renderer for `ak ps`'s online table: the shared status columns plus
/// the config path (from the projection's per-program `config_path`), the
/// description (supplied by the CLI from the local registry, keyed by app
/// name) and the PENDING marker. An empty program list renders the
/// registration hint.
pub(crate) fn render_ps_table(
    v: &serde_json::Value,
    descriptions: &std::collections::BTreeMap<String, String>,
) -> String {
    let pending = PendingView::from_status(v);
    let mut rows = program_rows(v, descriptions);
    mark_pending(&mut rows, &pending);
    if rows.is_empty() {
        return ps_empty_hint(&pending.summary);
    }
    sort_rows(&mut rows);
    render_ps_rows(&rows, &pending.summary)
}

/// Pure renderer for `ak ps --all` (online): the projection is authoritative;
/// registry apps it does not cover are appended and labelled not applied. A
/// registry-only app that is also pending-added carries the `new` marker.
/// Every row carries the registry ORIGIN marker joined by app name
/// (add-compose-up task 1.5).
pub(crate) fn render_ps_all_table(
    v: &serde_json::Value,
    descriptions: &std::collections::BTreeMap<String, String>,
    registry: &[RegistryRow],
) -> String {
    let pending = PendingView::from_status(v);
    let mut rows = program_rows(v, descriptions);
    mark_pending(&mut rows, &pending);
    // Standalone programs have no app: the ORIGIN marker and the registry
    // dedupe are keyed by the record (program) name for them (D3/D7).
    let origins: std::collections::BTreeMap<&str, &str> = registry
        .iter()
        .map(|a| (a.name.as_str(), a.origin.as_str()))
        .collect();
    for row in rows.iter_mut() {
        let key = if row.app.is_empty() {
            row.name.as_str()
        } else {
            row.app.as_str()
        };
        if let Some(o) = origins.get(key) {
            row.origin = (*o).to_string();
        }
    }
    let known: std::collections::BTreeSet<String> = rows
        .iter()
        .map(|r| {
            if r.app.is_empty() {
                r.name.clone()
            } else {
                r.app.clone()
            }
        })
        .collect();
    for app in registry.iter().filter(|a| !known.contains(&a.name)) {
        let standalone = app.origin == crate::registry::Origin::Run;
        rows.push(StatusRow {
            name: app.name.clone(),
            // A standalone record is not an app; the APP column renders `-`.
            app: if standalone {
                String::new()
            } else {
                app.name.clone()
            },
            display_name: app.display_name.clone(),
            state: "not-applied".to_string(),
            pid: "-".to_string(),
            restarts: "-".to_string(),
            unhealthy: "-".to_string(),
            pending: if pending.apps_added.contains(&app.name) {
                "new".to_string()
            } else {
                String::new()
            },
            config: app.path.clone(),
            description: description_cell(app.description.as_deref()),
            origin: app.origin.as_str().to_string(),
        });
    }
    if rows.is_empty() {
        return ps_empty_hint(&pending.summary);
    }
    sort_rows(&mut rows);
    render_table(&rows, &PS_ALL_HEADER, &pending.summary, PsColumns::All)
}

/// Pure renderer for the offline `ps --all` degradation: a daemon-offline
/// note followed by the local registry listing (name / config path /
/// description / origin marker). Exit code is 0 by contract.
pub(crate) fn render_registry_listing(registry: &[RegistryRow], offline: bool) -> String {
    let mut flat: Vec<RegistryRow> = registry.to_vec();
    flat.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = String::new();
    if offline {
        out.push_str("daemon offline — showing the local registry only\n");
    }
    if flat.is_empty() {
        out.push_str(&ps_empty_hint(&[]));
        return out;
    }
    let header = ["NAME", "CONFIG", "DESCRIPTION", "ORIGIN"];
    let table: Vec<[String; 4]> = flat
        .iter()
        .map(|a| {
            // App rows follow the `ps` APP column rule (`显示名 (id)`);
            // standalone records (adhoc/) show their record name.
            let label = if a.origin == crate::registry::Origin::Run {
                a.name.clone()
            } else {
                app_cell(&a.name, a.display_name.as_deref())
            };
            [
                label,
                a.path.clone(),
                description_cell(a.description.as_deref()),
                a.origin.as_str().to_string(),
            ]
        })
        .collect();
    let mut width = [0usize; 4];
    for (i, h) in header.iter().enumerate() {
        width[i] = h.width();
    }
    for row in &table {
        for (i, cell) in row.iter().enumerate() {
            width[i] = width[i].max(cell.width());
        }
    }
    out.push_str(&emit_cells(
        &header.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &width,
    ));
    out.push_str(&separator(&width));
    for row in table {
        out.push_str(&emit_cells(&row, &width));
    }
    out
}

/// The registration hint, followed by the pending summary when there is one:
/// an app whose file failed to load leaves no program row, so the tail
/// summary is the only place `ps` can report it.
fn ps_empty_hint(summary: &[String]) -> String {
    let mut out = "no programs (register an app with `ak compose <dir>`)\n".to_string();
    for line in summary {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn sort_rows(rows: &mut [StatusRow]) {
    rows.sort_by(|a, b| (&a.app, &a.name).cmp(&(&b.app, &b.name)));
}

/// Render the `ps` column set, then the pending summary lines (if any).
fn render_ps_rows(rows: &[StatusRow], summary: &[String]) -> String {
    render_table(rows, &PS_HEADER, summary, PsColumns::Status)
}

/// Render a table over the shared column set. [`PsColumns::Shell`] keeps the
/// first seven columns, [`PsColumns::Status`] the full `ps` nine, and
/// [`PsColumns::All`] adds the registry ORIGIN marker.
fn render_table(
    rows: &[StatusRow],
    header: &[&str],
    summary: &[String],
    cols: PsColumns,
) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            // A standalone program belongs to no app: its APP cell is `-`
            // (add-standalone-programs D7). The projection reports an empty
            // `app` for those records.
            let app = if r.app.is_empty() {
                "-".to_string()
            } else {
                app_cell(&r.app, r.display_name.as_deref())
            };
            let all = vec![
                r.name.clone(),
                app,
                r.state.clone(),
                r.pid.clone(),
                r.restarts.clone(),
                r.unhealthy.clone(),
                r.pending.clone(),
                r.config.clone(),
                r.description.clone(),
                r.origin.clone(),
            ];
            match cols {
                PsColumns::Shell => all[..STATUS_WIDTH].to_vec(),
                PsColumns::Status => all[..9].to_vec(),
                PsColumns::All => all,
            }
        })
        .collect();
    let mut width = vec![0usize; header.len()];
    for (i, h) in header.iter().enumerate() {
        width[i] = h.width();
    }
    for row in &cells {
        for (i, cell) in row.iter().enumerate() {
            width[i] = width[i].max(cell.width());
        }
    }
    let mut out = String::new();
    out.push_str(&emit_cells(
        &header.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &width,
    ));
    out.push_str(&separator(&width));
    for row in &cells {
        out.push_str(&emit_cells(row, &width));
    }
    for line in summary {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// One table line: left-aligned cells padded to their display width, two-space
/// gutters, no trailing spaces on the last column. Padding is computed with
/// `UnicodeWidthStr` so East Asian wide characters keep the columns aligned.
fn emit_cells(cells: &[String], width: &[usize]) -> String {
    let mut line = String::new();
    for (i, cell) in cells.iter().enumerate() {
        line.push_str(cell);
        if i + 1 != cells.len() {
            let used = cell.width();
            line.push_str(&" ".repeat(width[i].saturating_sub(used)));
            line.push_str("  ");
        }
    }
    line.push('\n');
    line
}

/// The APP cell: `显示名 (id)` when a display name is declared, the bare app
/// id otherwise (byte-identical to the pre-display-name output).
fn app_cell(app: &str, display_name: Option<&str>) -> String {
    match display_name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} ({app})"),
        None => app.to_string(),
    }
}

/// Display columns a DESCRIPTION cell may occupy before truncation.
const DESC_COLUMNS: usize = 60;

/// The DESCRIPTION cell: the first line of `desc`, truncated to
/// [`DESC_COLUMNS`] display columns with a trailing `…`; `-` when undeclared.
fn description_cell(desc: Option<&str>) -> String {
    let Some(first) = desc
        .and_then(|d| d.lines().next())
        .filter(|l| !l.is_empty())
    else {
        return "-".to_string();
    };
    if first.width() <= DESC_COLUMNS {
        return first.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in first.chars() {
        let w = ch.width().unwrap_or(0);
        // Leave room for the trailing ellipsis (one column).
        if used + w > DESC_COLUMNS - 1 {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn separator(width: &[usize]) -> String {
    let mut s = width
        .iter()
        .map(|w| "-".repeat(*w))
        .collect::<Vec<_>>()
        .join("  ");
    s.push('\n');
    s
}

/// Pure renderer for the status table (the `GET /v1/status` projection is its
/// input), so both callers share one format and it is unit-testable without a
/// live daemon. An empty program list renders the registration hint.
pub(crate) fn render_status_table(v: &serde_json::Value) -> String {
    let pending = PendingView::from_status(v);
    let empty = std::collections::BTreeMap::new();
    let mut rows = program_rows(v, &empty);
    mark_pending(&mut rows, &pending);
    if rows.is_empty() {
        return ps_empty_hint(&pending.summary);
    }
    sort_rows(&mut rows);
    let header = [
        "NAME",
        "APP",
        "STATE",
        "PID",
        "RESTARTS",
        "UNHEALTHY",
        "PENDING",
    ];
    render_table(&rows, &header, &pending.summary, PsColumns::Shell)
}

fn str_field(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("-")
        .to_string()
}

// -- webui open (shared with `ak webui`) ------------------------------------

/// `open` (shell-client spec): consume the control plane's console status,
/// refuse to launch when the console is unusable (keeping the enable hint),
/// probe `/api/health`, then launch the shared browser command. The URL comes
/// from [`crate::webui_open`], so `ak webui` and `open` cannot drift.
fn open_webui(c: &Client) -> Result<()> {
    let status = match c.webui() {
        Ok(status) => status,
        Err(e) => {
            eprintln!(
                "{}",
                crate::webui_open::shell_hint(crate::webui_open::DEFAULT_WEBUI_URL)
            );
            bail!("{e:#}");
        }
    };
    let url = match crate::webui_open::shell_target(&status) {
        Ok(url) => url,
        Err(hint) => {
            eprintln!("{hint}");
            bail!("webui console is not available");
        }
    };
    if let Err(e) = crate::webui_open::webui_health(&status.url) {
        eprintln!("{}", crate::webui_open::shell_hint(&status.url));
        bail!("{e:#}");
    }
    // Same handoff rules as `ak webui`: with no locatable caller session the
    // browser stays closed (exit-code-less shell: one warning, keep going).
    let route = crate::webui_open::current_route();
    if let Some(caller) = route.handoff_without_session() {
        eprintln!("{}", crate::webui_open::no_session_warning(caller));
        return Ok(());
    }
    crate::webui_open::launch_routed(&route, &url)?;
    // Shares URL construction with `ak webui` (webui-open-best-effort): the
    // shell keeps its own `opening <url>` output — it has no process exit code,
    // so the CLI's bare-URL stream layout does not apply here.
    println!("opening {url}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<ShellCmd> {
        parse_line(line).unwrap()
    }

    #[test]
    fn blank_and_comments() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("   "), None);
    }

    #[test]
    fn aliases_and_basic_commands() {
        assert_eq!(parse("?"), Some(ShellCmd::Help));
        assert_eq!(parse("quit"), Some(ShellCmd::Exit));
        assert_eq!(parse("exit"), Some(ShellCmd::Exit));
        assert_eq!(parse("ps"), Some(ShellCmd::Ps));
        assert_eq!(parse("pending"), Some(ShellCmd::Pending));
        assert_eq!(
            parse("apply"),
            Some(ShellCmd::Apply {
                app: None,
                program: None,
                restart: false
            })
        );
        assert_eq!(
            parse("apply myapp --restart"),
            Some(ShellCmd::Apply {
                app: None,
                program: Some("myapp".into()),
                restart: true
            })
        );
        assert_eq!(
            parse("apply myapp/all --restart"),
            Some(ShellCmd::Apply {
                app: Some("myapp".into()),
                program: None,
                restart: true
            })
        );
        assert_eq!(
            parse("apply myapp web"),
            Some(ShellCmd::Apply {
                app: Some("myapp".into()),
                program: Some("web".into()),
                restart: false
            })
        );
        assert_eq!(
            parse("apply myapp/web"),
            Some(ShellCmd::Apply {
                app: Some("myapp".into()),
                program: Some("web".into()),
                restart: false
            })
        );
        assert!(parse_line("apply --bogus").is_err());
        assert!(parse_line("apply all").is_err(), "bare `all` is reserved");
        assert!(parse_line("apply /web").is_err());
        assert!(
            parse_line("apply a b c").is_err(),
            "too many positional args"
        );
        assert_eq!(parse("open"), Some(ShellCmd::Open));
        assert_eq!(parse("shutdown"), Some(ShellCmd::Shutdown));
    }

    #[test]
    fn unknown_and_missing_args() {
        assert!(parse_line("sttaus").is_err());
        assert!(parse_line("start").is_err(), "`start` needs an app name");
        assert!(parse_line("log").is_err());
        assert!(parse_line("log web --tail").is_err());
        assert!(parse_line("log web --stream both").is_err());
    }

    /// `remove <target>` is a first-class verb taking one unified target
    /// (add-standalone-programs D6): `<program>` removes a standalone record,
    /// `<app>/all` the whole app; the two-position form is not accepted.
    #[test]
    fn remove_parsing() {
        assert_eq!(parse("remove web"), Some(ShellCmd::Remove("web".into())));
        assert_eq!(
            parse("remove web/all"),
            Some(ShellCmd::Remove("web/all".into()))
        );
        assert!(parse_line("remove").is_err(), "remove needs a target");
        assert!(
            parse_line("remove a b").is_err(),
            "remove takes exactly one target"
        );
        assert!(parse_line("remove all").is_err(), "bare `all` is reserved");
        assert!(parse_line("remove a/b/c").is_err());
        // The help text documents the verb and the stop-first contract.
        assert!(HELP_TEXT.contains("remove <target>"));
        assert!(HELP_TEXT.contains("stop <target>"));
        // The unified target grammar is spelled out; no `--app` remnants.
        assert!(HELP_TEXT.contains("<app>/all"), "{HELP_TEXT}");
        assert!(!HELP_TEXT.contains("--app"), "{HELP_TEXT}");
    }

    // -- `remove <app>` against a fake control plane (task 2.3) --------------

    #[cfg(unix)]
    fn http_ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[cfg(unix)]
    fn http_status(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// Bind a private unix socket and answer one request with `response`.
    /// Returns (config, request handle).
    #[cfg(unix)]
    fn fake_daemon(
        tag: &str,
        response: String,
    ) -> (crate::config::DaemonConfig, std::thread::JoinHandle<String>) {
        let dir =
            std::env::temp_dir().join(format!("ak-test-shell-remove-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ak.sock");
        let ep = crate::transport::Endpoint::parse(&sock.display().to_string()).unwrap();
        let mut listener = ep.bind().unwrap();
        let req = std::thread::spawn(move || {
            let mut conn = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut byte = [0u8; 1];
            while !raw.ends_with(b"\r\n\r\n") {
                if std::io::Read::read(&mut conn, &mut byte).unwrap_or(0) == 0 {
                    break;
                }
                raw.push(byte[0]);
            }
            std::io::Write::write_all(&mut conn, response.as_bytes()).unwrap();
            let req = String::from_utf8_lossy(&raw).into_owned();
            let _ = std::fs::remove_dir_all(&dir);
            req
        });
        let cfg = toml::from_str(&format!(
            "[daemon]\nsocket = {:?}\n",
            sock.to_string_lossy()
        ))
        .unwrap();
        (cfg, req)
    }

    /// A successful app remove routes to the app endpoint and keeps the shell
    /// alive (REPL contract).
    #[cfg(unix)]
    #[test]
    fn remove_success_keeps_the_session() {
        let (cfg, req) = fake_daemon(
            "ok",
            http_ok(
                r#"{"app":"web","config_path":"/tmp/apps/web.toml","deleted_file":true,"kept_config":null,"programs":["api"],"applied":true,"standalone":false,"result":"app[web] removed; no apply needed"}"#,
            ),
        );
        let c = Client::from_config(&cfg);
        let outcome = execute(&c, &ShellCmd::Remove("web/all".into())).unwrap();
        assert!(matches!(outcome, Outcome::Continue), "the shell stays up");
        let req = req.join().unwrap();
        assert!(
            req.starts_with("POST /v1/apps/web/remove HTTP/1.1\r\n"),
            "the shell reuses the control-plane client: {req}"
        );
    }

    /// A standalone remove routes to the program endpoint (D6/control-plane
    /// remove endpoints), never to `/v1/apps`.
    #[cfg(unix)]
    #[test]
    fn remove_standalone_routes_to_the_program_endpoint() {
        let (cfg, req) = fake_daemon(
            "standalone",
            http_ok(
                r#"{"app":"","config_path":"/tmp/apps/adhoc/agent.toml","deleted_file":true,"kept_config":null,"programs":["agent"],"applied":false,"standalone":true,"result":"standalone program[agent] removed; no apply needed"}"#,
            ),
        );
        let c = Client::from_config(&cfg);
        execute(&c, &ShellCmd::Remove("agent".into())).unwrap();
        let req = req.join().unwrap();
        assert!(
            req.starts_with("POST /v1/programs/agent/remove HTTP/1.1\r\n"),
            "a bare target is a standalone program: {req}"
        );
    }

    /// A 409 surfaces the backend's blocking-program message with the
    /// stop-first remedy; `-e` maps it to exit 1 while the REPL stays alive.
    #[cfg(unix)]
    #[test]
    fn remove_conflict_reports_blockers_and_keeps_the_session() {
        let (cfg, req) = fake_daemon(
            "409",
            http_status(
                "409 Conflict",
                r#"{"error":"app \"web\" still has live program(s): api (running); run `ak stop web` first, then remove"}"#,
            ),
        );
        let c = Client::from_config(&cfg);
        let err =
            execute(&c, &ShellCmd::Remove("web/all".into())).expect_err("a conflict is an error");
        let text = format!("{err:#}");
        assert!(text.contains("api (running)"), "blockers survive: {text}");
        assert!(text.contains("ak stop web"), "remedy survives: {text}");
        assert_eq!(
            client::exit_code_of(&err),
            1,
            "`-e` maps a conflict to exit 1: {text}"
        );
        req.join().unwrap();
    }

    /// Offline and unknown-target removals use the shared exit classes (3 and 1).
    #[cfg(unix)]
    #[test]
    fn remove_offline_and_unknown_app_exit_classes() {
        let dir = std::env::temp_dir().join(format!("ak-test-shell-off-{}", std::process::id()));
        let cfg: crate::config::DaemonConfig = toml::from_str(&format!(
            "[daemon]\nsocket = {:?}\n",
            dir.join("ak.sock").to_string_lossy()
        ))
        .unwrap();
        let c = Client::from_config(&cfg);
        let err = execute(&c, &ShellCmd::Remove("web/all".into())).expect_err("no daemon");
        assert_eq!(client::exit_code_of(&err), 3);

        let (cfg, req) = fake_daemon(
            "404",
            http_status("404 Not Found", r#"{"error":"unknown app \"ghost\""}"#),
        );
        let c = Client::from_config(&cfg);
        let err = execute(&c, &ShellCmd::Remove("ghost/all".into())).expect_err("unknown app");
        assert!(format!("{err:#}").contains("unknown app"), "{err:#}");
        assert_eq!(client::exit_code_of(&err), 1);
        req.join().unwrap();
    }

    /// An app-internal program cannot be removed on its own (D6): the shell
    /// rejects it with a usage error before any request is sent.
    #[test]
    fn remove_app_program_is_a_usage_error() {
        assert!(matches!(
            parse("remove web/api"),
            Some(ShellCmd::Remove(t)) if t == "web/api"
        ));
        let cfg: crate::config::DaemonConfig =
            toml::from_str("[daemon]\nsocket = \"/nonexistent/ak-shell-remove.sock\"\n").unwrap();
        let c = Client::from_config(&cfg);
        let err = execute(&c, &ShellCmd::Remove("web/api".into()))
            .expect_err("an app program target is rejected");
        let text = format!("{err:#}");
        assert!(text.contains("cannot be removed on its own"), "{text}");
        assert!(text.contains("compose declaration"), "{text}");
    }

    /// actions: start/stop/restart take the unified target grammar
    /// `<program> | <app>/<program> | <app>/all`; `--app` is gone.
    #[test]
    fn target_parsing_app_and_program() {
        assert_eq!(
            parse("start web"),
            Some(ShellCmd::Start(Target::Program("web".into())))
        );
        assert_eq!(
            parse("stop web"),
            Some(ShellCmd::Stop(Target::Program("web".into())))
        );
        assert_eq!(
            parse("restart gateway"),
            Some(ShellCmd::Restart(Target::Program("gateway".into())))
        );
        assert_eq!(
            parse("start web/all"),
            Some(ShellCmd::Start(Target::AppAll("web".into())))
        );
        assert_eq!(
            parse("stop gateway/all"),
            Some(ShellCmd::Stop(Target::AppAll("gateway".into())))
        );
        assert_eq!(
            parse("start web/api"),
            Some(ShellCmd::Start(Target::AppProgram {
                app: "web".into(),
                program: "api".into()
            }))
        );
        assert_eq!(
            parse("start web api"),
            Some(ShellCmd::Start(Target::AppProgram {
                app: "web".into(),
                program: "api".into()
            }))
        );
        assert_eq!(
            parse("stop demo worker"),
            Some(ShellCmd::Stop(Target::AppProgram {
                app: "demo".into(),
                program: "worker".into()
            }))
        );
        // A missing target, too many positionals, the removed --app flag, or
        // the reserved bare `all`: errors.
        assert!(parse_line("start").is_err());
        assert!(parse_line("start --app web").is_err());
        assert!(parse_line("start a b c").is_err());
        assert!(parse_line("stop --bogus x").is_err());
        assert!(parse_line("start all").is_err());
        assert!(parse_line("start /api").is_err());
        assert!(parse_line("start a/b/c").is_err());
    }

    /// The retired words are unknown and get the successor hint (shell-client
    /// spec): `status`/`st` → `ps`, `reload` → `pending`/`apply`, `run` → gone.
    #[test]
    fn retired_words_are_unknown_with_successors() {
        for (word, want) in [
            ("status", "ps"),
            ("st", "ps"),
            ("sttaus", "ps"),
            ("reload", "pending"),
            ("run web", "start"),
        ] {
            let e = parse_line(word).unwrap_err().to_string();
            assert!(e.contains("unknown command"), "{word}: {e}");
            assert!(e.contains(want), "{word} should hint {want}: {e}");
        }
    }

    /// actions: `action`/`signal` verbs parse two positional arguments.
    #[test]
    fn action_and_signal_parsing() {
        assert_eq!(
            parse("action api upgrade"),
            Some(ShellCmd::Action {
                program: "api".into(),
                name: "upgrade".into()
            })
        );
        assert_eq!(
            parse("signal web SIGUSR1"),
            Some(ShellCmd::Signal {
                program: "web".into(),
                signal: "SIGUSR1".into()
            })
        );
        assert!(parse_line("action api").is_err(), "needs two args");
        assert!(parse_line("action api upgrade extra").is_err());
        assert!(parse_line("signal web").is_err());
        // The new words are reachable via the typo hint.
        assert!(similar_hint("actoin").contains("action"));
        assert!(similar_hint("signl").contains("signal"));
    }

    /// actions: `-e` single-command mode passes an action's exit code through
    /// via the ActionExit carrier (checked here without a daemon).
    #[test]
    fn action_exit_code_carrier_downcasts() {
        let e: anyhow::Error =
            anyhow::Error::new(ActionExit(3)).context("action p.a exited with code 3");
        assert_eq!(e.downcast_ref::<ActionExit>().map(|a| a.0), Some(3));
        let e: anyhow::Error = anyhow::anyhow!("daemon unreachable");
        assert_eq!(e.downcast_ref::<ActionExit>().map(|a| a.0), None);
    }

    #[test]
    fn log_flags() {
        assert_eq!(
            parse("log web"),
            Some(ShellCmd::Log {
                name: "web".into(),
                follow: false,
                tail: 20,
                stream: "out".into()
            })
        );
        assert_eq!(
            parse("log web -f --tail 100 --stream err"),
            Some(ShellCmd::Log {
                name: "web".into(),
                follow: true,
                tail: 100,
                stream: "err".into()
            })
        );
        // quoted program name
        assert_eq!(
            parse("log \"my app\" -f"),
            Some(ShellCmd::Log {
                name: "my app".into(),
                follow: true,
                tail: 20,
                stream: "out".into()
            })
        );
    }

    #[test]
    fn similar_hint_suggests() {
        assert!(similar_hint("pss").contains("ps"));
        assert!(similar_hint("resart").contains("restart"));
        assert!(similar_hint("startt").contains("start"));
        assert!(!similar_hint("zzzzz").contains("did you mean"));
    }
    #[test]
    fn status_table_alignment() {
        // Pure formatting check: the shared renderer lines columns up and
        // flags unhealthy programs. Same input the shell `ps` built-in
        // consumes (the top-level `ps` adds two registry columns on top).
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "app": "demo", "state": "running", "pid": 42,
                 "total_exits": 1, "unhealthy": false},
                {"name": "worker-a", "app": "demo", "state": "backoff", "pid": null,
                 "total_exits": 0, "unhealthy": true}
            ]
        });
        let out = render_status_table(&v);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 4, "header + separator + 2 rows: {out}");
        assert!(lines[0].starts_with("NAME"), "{out}");
        assert!(lines[0].contains("APP") && lines[0].contains("STATE"));
        assert!(lines[0].contains("PID") && lines[0].contains("RESTARTS"));
        assert!(lines[0].contains("UNHEALTHY"));
        assert!(
            lines[0].contains("PENDING"),
            "the shared renderer has the column: {out}"
        );
        assert!(lines[1].starts_with("----"), "{out}");
        assert!(lines[2].contains("web") && lines[2].contains("42"));
        assert!(lines[3].contains("worker-a"));
        assert!(lines[3].contains("yes"), "unhealthy marked: {out}");
        // No JSON braces in the table form.
        assert!(!out.contains('{') && !out.contains('}'), "{out}");
    }

    /// An empty program list renders the registration hint (both callers).
    #[test]
    fn status_table_empty_hint() {
        let v = serde_json::json!({ "programs": [] });
        let out = render_status_table(&v);
        assert!(out.contains("no programs"), "{out}");
    }

    fn projection() -> serde_json::Value {
        serde_json::json!({
            "programs": [
                {"name": "web", "app": "demo", "state": "running", "pid": 42,
                 "total_exits": 1, "unhealthy": false,
                 "config_path": "/opt/demo/appkeeper.toml"},
                {"name": "worker", "app": "demo", "state": "backoff", "pid": null,
                 "total_exits": 0, "unhealthy": true,
                 "config_path": "/opt/demo/appkeeper.toml"},
                {"name": "api", "app": "gateway", "state": "running", "pid": 7,
                 "total_exits": 0, "unhealthy": false, "config_path": null}
            ]
        })
    }

    /// 4.1: `ps` adds the config path (per-program `config_path`) and the
    /// description (CLI-side, keyed by app name) to the shell status columns.
    #[test]
    fn ps_table_adds_config_path_and_description() {
        let mut desc = std::collections::BTreeMap::new();
        desc.insert("demo".to_string(), "the demo app".to_string());
        let out = render_ps_table(&projection(), &desc);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 5, "header + separator + 3 rows: {out}");
        let header = lines[0];
        for col in ["NAME", "APP", "STATE", "PID", "RESTARTS", "UNHEALTHY"] {
            assert!(header.contains(col), "missing {col}: {header}");
        }
        assert!(
            header.contains("CONFIG") && header.contains("DESCRIPTION"),
            "{header}"
        );
        assert!(lines[1].starts_with("----"), "{out}");
        // Rows are ordered by (app, name): demo/web, demo/worker, gateway/api.
        assert!(lines[2].contains("web") && lines[2].contains("/opt/demo/appkeeper.toml"));
        assert!(
            lines[2].contains("the demo app"),
            "description comes from the registry: {out}"
        );
        assert!(
            lines[3].contains("worker") && lines[3].contains("yes"),
            "{out}"
        );
        // An app without a registry description shows a placeholder.
        assert!(lines[4].contains("api") && lines[4].contains("-"));
        assert!(!out.contains('{') && !out.contains('}'), "{out}");
    }

    /// control-plane: the default view takes DESCRIPTION from the daemon
    /// projection; the client-side map is only a fallback (and plain `ps` no
    /// longer reads the local registry to fill it).
    #[test]
    fn ps_table_prefers_the_projection_description() {
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "app": "demo", "state": "running", "pid": 1,
                 "total_exits": 0, "unhealthy": false,
                 "config_path": "/opt/demo/appkeeper.toml",
                 "description": "from the daemon"},
                {"name": "worker", "app": "demo", "state": "running", "pid": 2,
                 "total_exits": 0, "unhealthy": false, "config_path": null}
            ]
        });
        let mut desc = std::collections::BTreeMap::new();
        desc.insert("demo".to_string(), "from the registry".to_string());
        let out = render_ps_table(&v, &desc);
        let web = out.lines().find(|l| l.contains("web")).unwrap_or("");
        assert!(web.contains("from the daemon"), "projection wins: {out}");
        assert!(!web.contains("from the registry"), "{out}");
        let worker = out.lines().find(|l| l.contains("worker")).unwrap_or("");
        assert!(
            worker.contains("from the registry"),
            "the map stays the fallback: {out}"
        );
    }

    /// 4.2: the APP column renders `显示名 (id)` for apps that declare a
    /// display name; undeclared apps and standalone programs keep the bare id
    /// and `-` respectively.
    #[test]
    fn ps_app_column_renders_display_name_and_id() {
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "app": "demo", "app_name": "商城前台",
                 "state": "running", "pid": 1, "total_exits": 0,
                 "unhealthy": false, "config_path": "/opt/demo/appkeeper.toml"},
                {"name": "api", "app": "gateway", "app_name": null,
                 "state": "running", "pid": 2, "total_exits": 0,
                 "unhealthy": false, "config_path": "/opt/gateway/appkeeper.toml"},
                {"name": "agent", "app": "", "standalone": true,
                 "state": "running", "pid": 3, "total_exits": 0,
                 "unhealthy": false, "config_path": "/opt/adhoc/agent.toml"}
            ]
        });
        let out = render_ps_table(&v, &std::collections::BTreeMap::new());
        let web = out.lines().find(|l| l.contains("web")).unwrap();
        assert!(web.contains("商城前台 (demo)"), "{out}");
        let api = out.lines().find(|l| l.contains("api")).unwrap();
        let cells: Vec<&str> = api.split_whitespace().collect();
        assert_eq!(cells[1], "gateway", "undeclared stays the bare id: {out}");
        let agent = out.lines().find(|l| l.contains("agent")).unwrap();
        let cells: Vec<&str> = agent.split_whitespace().collect();
        assert_eq!(cells[1], "-", "standalone stays `-`: {out}");
    }

    /// 4.1: East Asian wide characters occupy two display columns, so the
    /// columns after a CJK display name (or description) stay aligned.
    #[test]
    fn table_columns_align_across_wide_characters() {
        let v = serde_json::json!({
            "programs": [
                {"name": "web", "app": "demo", "app_name": "商城前台",
                 "state": "running", "pid": 1, "total_exits": 0,
                 "unhealthy": false},
                {"name": "api", "app": "gateway", "app_name": "支付网关",
                 "state": "backoff", "pid": null, "total_exits": 0,
                 "unhealthy": true}
            ]
        });
        let out = render_status_table(&v);
        let lines: Vec<&str> = out.lines().collect();
        let boundary = |line: &str, needle: &str| -> usize {
            let at = line
                .find(needle)
                .unwrap_or_else(|| panic!("{needle}: {out}"));
            line[..at].width()
        };
        let header = boundary(lines[0], "STATE");
        assert_eq!(boundary(lines[2], "running"), header, "{out}");
        assert_eq!(boundary(lines[3], "backoff"), header, "{out}");
        // The separator spans exactly the header's display width.
        assert_eq!(lines[1].width(), lines[0].width(), "{out}");
        // Every rendered row carries the wide character verbatim.
        assert!(
            out.contains("商城前台") && out.contains("支付网关"),
            "{out}"
        );
    }

    /// 4.3: the DESCRIPTION cell keeps the first line only and truncates to
    /// 60 display columns with a trailing `…`.
    #[test]
    fn description_cell_takes_first_line_and_truncates() {
        assert_eq!(description_cell(None), "-");
        assert_eq!(description_cell(Some("")), "-");
        assert_eq!(description_cell(Some("a\nb\nc")), "a");
        assert_eq!(description_cell(Some("短描述")), "短描述");

        let long = "a".repeat(120);
        let cut = description_cell(Some(&long));
        assert!(cut.ends_with('…'), "{cut}");
        assert_eq!(cut.width(), 60, "{cut}");
        assert_eq!(cut.chars().count(), 60, "{cut}");

        // Wide characters are cut on a display-column boundary, never mid-cell.
        let wide = "中".repeat(40);
        let cut = description_cell(Some(&wide));
        assert!(cut.ends_with('…'), "{cut}");
        assert!(cut.width() <= 60, "{cut}");
    }

    /// 4.2/4.3: the offline `ps --all` listing follows the same APP column and
    /// description rules; standalone records keep their program name.
    #[test]
    fn registry_listing_uses_display_name_and_truncated_desc() {
        let long = format!("first line\n{}", "b".repeat(120));
        let registry = vec![
            RegistryRow {
                name: "shop-web".to_string(),
                display_name: Some("商城前台".to_string()),
                path: "/opt/shop-web/appkeeper.toml".to_string(),
                description: Some(long),
                origin: crate::registry::Origin::Compose,
            },
            RegistryRow {
                name: "agent".to_string(),
                display_name: Some("ignored".to_string()),
                path: "/opt/adhoc/agent.toml".to_string(),
                description: Some("standalone".to_string()),
                origin: crate::registry::Origin::Run,
            },
        ];
        let out = render_registry_listing(&registry, false);
        let app = out.lines().find(|l| l.contains("shop-web")).unwrap();
        assert!(app.starts_with("商城前台 (shop-web)"), "{out}");
        assert!(app.contains("first line"), "{out}");
        assert!(
            !app.contains("second") && !app.contains(&"b".repeat(61)),
            "{out}"
        );
        let agent = out.lines().find(|l| l.contains("agent")).unwrap();
        assert!(
            agent.starts_with("agent "),
            "standalone keeps its name: {out}"
        );
        assert!(!agent.contains("ignored"), "{out}");
    }

    /// 4.1: the empty projection renders the registration hint.
    #[test]
    fn ps_table_empty_hint() {
        let desc = std::collections::BTreeMap::new();
        let out = render_ps_table(&serde_json::json!({ "programs": [] }), &desc);
        assert!(out.contains("no programs"), "{out}");
        // A projection without a `programs` array is empty too.
        let out = render_ps_table(&serde_json::json!({}), &desc);
        assert!(out.contains("no programs"), "{out}");
        assert_eq!(
            out,
            "no programs (register an app with `ak compose <dir>`)\n"
        );
    }

    /// The hint does not swallow the pending summary: an app whose file
    /// failed to load leaves no program row, so the tail summary is the only
    /// place `ps` can report it (control-plane spec).
    #[test]
    fn ps_table_empty_hint_keeps_pending_summary() {
        let desc = std::collections::BTreeMap::new();
        let v = serde_json::json!({
            "programs": [],
            "pending": {
                "programs": [],
                "apps_added": [],
                "apps_removed": [],
                "daemon_hints": [],
                "errors": ["app[demo] not loaded: program[p]: invalid user"],
            },
        });
        let want = "no programs (register an app with `ak compose <dir>`)\n\
                    pending: app[demo] not loaded: program[p]: invalid user\n\
                    pending: run `ak apply` to apply\n";
        assert_eq!(render_ps_table(&v, &desc), want);
        // The shell's `ps` shares the renderer.
        assert_eq!(render_status_table(&v), want);
    }

    /// 4.3: `ps --all` online — the projection is authoritative and the
    /// registry only fills in apps it does not cover, labelled not applied.
    /// 1.5: every row carries the ORIGIN marker joined by app name.
    #[test]
    fn ps_all_joins_registry_only_for_missing_apps() {
        let desc = std::collections::BTreeMap::new();
        let registry = vec![
            RegistryRow {
                name: "demo".to_string(),
                display_name: None,
                path: "/opt/demo/appkeeper.toml".to_string(),
                description: Some("the demo app".to_string()),
                origin: crate::registry::Origin::Compose,
            },
            RegistryRow {
                name: "pending-app".to_string(),
                display_name: None,
                path: "/opt/pending/appkeeper.toml".to_string(),
                description: Some("registered but not applied".to_string()),
                origin: crate::registry::Origin::Run,
            },
        ];
        let out = render_ps_all_table(&projection(), &desc, &registry);
        let lines: Vec<&str> = out.lines().collect();
        // header + separator + 3 programs + 1 registry-only app.
        assert_eq!(lines.len(), 6, "{out}");
        assert!(
            lines[0].contains("ORIGIN"),
            "the origin column is on: {out}"
        );
        assert_eq!(
            lines.iter().filter(|l| l.contains("pending-app")).count(),
            1,
            "the registry-only app is listed exactly once: {out}"
        );
        let added = lines.iter().find(|l| l.contains("pending-app")).unwrap();
        assert!(added.contains("not-applied"), "{added}");
        assert!(
            added.contains("/opt/pending/appkeeper.toml"),
            "the config object path is shown: {added}"
        );
        assert!(
            added.ends_with("run"),
            "the adhoc/ origin reads run: {added}"
        );
        // The already-loaded app is not duplicated from the registry, and its
        // rows inherit the registry origin.
        assert_eq!(
            lines.iter().filter(|l| l.contains("web")).count(),
            1,
            "no duplicate row for the applied app: {out}"
        );
        let web = lines.iter().find(|l| l.contains("web")).unwrap();
        assert!(web.ends_with("compose"), "demo is a compose record: {web}");
        // An app with no registry row renders the placeholder origin.
        let api = lines.iter().find(|l| l.contains("api")).unwrap();
        assert!(api.ends_with("-"), "no registry row: {api}");
    }

    /// 4.3 + 1.5: `ps --all` online with an empty registry is the projection
    /// plus the ORIGIN placeholder column.
    #[test]
    fn ps_all_without_registry_matches_plain_ps() {
        let desc = std::collections::BTreeMap::new();
        let v = projection();
        let all = render_ps_all_table(&v, &desc, &[]);
        let plain = render_ps_table(&v, &desc);
        // The ORIGIN column is appended; every other cell is identical.
        for (a, p) in all.lines().zip(plain.lines()) {
            assert!(
                a.starts_with(p.trim_end()),
                "ps --all row extends the ps row:\n  all:  {a:?}\n  ps:   {p:?}"
            );
        }
        assert!(all.contains("ORIGIN") && !plain.contains("ORIGIN"));
    }

    /// 5.3 / D7: a standalone program (empty projection `app`) shows `-` in
    /// the APP column, and `ps --all` labels its registry origin `run`
    /// without duplicating the row.
    #[test]
    fn ps_table_standalone_app_column_and_origin() {
        let v = serde_json::json!({
            "programs": [
                {"name": "agent", "app": "", "standalone": true,
                 "state": "running", "pid": 9, "total_exits": 0,
                 "unhealthy": false, "config_path": "/opt/app.d/adhoc/agent.toml"},
                {"name": "web", "app": "demo", "standalone": false,
                 "state": "running", "pid": 7, "total_exits": 0,
                 "unhealthy": false, "config_path": "/opt/app.d/demo.toml"}
            ]
        });
        let desc = std::collections::BTreeMap::new();
        let plain = render_ps_table(&v, &desc);
        let agent = plain.lines().find(|l| l.contains("agent")).unwrap();
        let cells: Vec<&str> = agent.split_whitespace().collect();
        assert_eq!(cells[0], "agent", "{agent}");
        assert_eq!(cells[1], "-", "standalone APP is `-`: {agent}");

        let registry = vec![RegistryRow {
            name: "agent".to_string(),
            display_name: None,
            path: "/opt/app.d/adhoc/agent.toml".to_string(),
            description: Some("standalone agent".to_string()),
            origin: crate::registry::Origin::Run,
        }];
        let all = render_ps_all_table(&v, &desc, &registry);
        // No duplicate row: the projection already covers the record.
        assert_eq!(
            all.lines().filter(|l| l.contains("agent")).count(),
            1,
            "{all}"
        );
        let agent = all.lines().find(|l| l.contains("agent")).unwrap();
        assert!(agent.ends_with("run"), "origin run: {agent}");
        let cells: Vec<&str> = agent.split_whitespace().collect();
        assert_eq!(cells[1], "-", "{agent}");
    }

    /// `ps` PENDING column: a program whose disk definition differs carries a
    /// short marker; the rest stay empty, and the app-level registration /
    /// error entries render as tail summary lines (control-plane spec).
    #[test]
    fn ps_table_marks_pending_and_renders_summary() {
        let mut v = projection();
        v["pending"] = serde_json::json!({
            "programs": [{"app": "demo", "program": "worker", "running": true}],
            "apps_added": ["fresh"],
            "apps_removed": [],
            "daemon_hints": [],
            "errors": [],
        });
        let desc = std::collections::BTreeMap::new();
        let out = render_ps_table(&v, &desc);
        let lines: Vec<&str> = out.lines().collect();
        let header = lines[0];
        assert!(header.contains("PENDING"), "{header}");
        let worker = lines.iter().find(|l| l.contains("worker")).unwrap();
        assert!(worker.contains("changed"), "worker is marked: {worker}");
        let web = lines.iter().find(|l| l.contains("web")).unwrap();
        assert!(!web.contains("changed"), "web carries no marker: {web}");
        // The tail summary names the new app and points at apply.
        assert!(
            out.contains("pending: app[fresh] registered (new)"),
            "{out}"
        );
        assert!(out.contains("pending: run `ak apply` to apply"), "{out}");
    }

    /// A `ps --all` registry-only app that is also pending-added carries the
    /// `new` marker; no pending section means no marker and no summary.
    #[test]
    fn ps_all_marks_pending_added_registry_rows() {
        let mut v = projection();
        v["pending"] = serde_json::json!({
            "programs": [],
            "apps_added": ["pending-app"],
            "apps_removed": [],
            "daemon_hints": [],
            "errors": [],
        });
        let desc = std::collections::BTreeMap::new();
        let registry = vec![RegistryRow {
            name: "pending-app".to_string(),
            display_name: None,
            path: "/opt/pending/appkeeper.toml".to_string(),
            description: None,
            origin: crate::registry::Origin::Compose,
        }];
        let out = render_ps_all_table(&v, &desc, &registry);
        let row = out
            .lines()
            .find(|l| l.contains("pending-app"))
            .expect("registry row");
        assert!(row.contains("new"), "pending-added app marked new: {row}");

        // Without pending data the column is empty and no summary follows.
        let plain = render_ps_all_table(&projection(), &desc, &[]);
        assert!(!plain.contains("pending:"), "{plain}");
        assert!(!plain.contains("changed"), "{plain}");
    }

    /// The shell `ps` built-in shares the renderer: the same table (including
    /// the PENDING marker) minus the two registry columns.
    #[test]
    fn status_table_shares_the_pending_column() {
        let mut v = projection();
        v["pending"] = serde_json::json!({
            "programs": [{"app": "gateway", "program": "api", "running": false}],
        });
        let out = render_status_table(&v);
        assert!(out.contains("PENDING"), "{out}");
        assert!(
            !out.contains("CONFIG") && !out.contains("DESCRIPTION"),
            "{out}"
        );
        let api = out.lines().find(|l| l.contains("api")).unwrap();
        assert!(api.contains("changed"), "{api}");
    }

    /// 4.3 + 1.5: the offline degradation is a daemon-offline note plus the
    /// local registry listing (name / config path / description / origin),
    /// exit code 0.
    #[test]
    fn registry_listing_offline_note_and_columns() {
        let registry = vec![
            RegistryRow {
                name: "zeta".to_string(),
                display_name: None,
                path: "/opt/zeta/appkeeper.toml".to_string(),
                description: None,
                origin: crate::registry::Origin::Run,
            },
            RegistryRow {
                name: "alpha".to_string(),
                display_name: None,
                path: "/opt/alpha/appkeeper.toml".to_string(),
                description: Some("alpha app".to_string()),
                origin: crate::registry::Origin::Compose,
            },
        ];
        let out = render_registry_listing(&registry, true);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].contains("daemon offline"), "{out}");
        assert!(lines[1].starts_with("NAME"), "{out}");
        assert!(lines[1].contains("CONFIG") && lines[1].contains("DESCRIPTION"));
        assert!(lines[1].contains("ORIGIN"), "{out}");
        assert!(lines[2].starts_with("----"), "{out}");
        // Sorted by name.
        assert!(
            lines[3].contains("alpha") && lines[3].contains("alpha app"),
            "{out}"
        );
        assert!(
            lines[3].ends_with("compose"),
            "alpha is a compose record: {out}"
        );
        assert!(lines[4].contains("zeta") && lines[4].contains("-"), "{out}");
        assert!(lines[4].ends_with("run"), "zeta is a run record: {out}");
        assert_eq!(lines.len(), 5, "{out}");

        // Without the offline flag there is no note (the online empty case).
        let plain = render_registry_listing(&registry, false);
        assert!(!plain.contains("daemon offline"), "{plain}");
        assert!(plain.starts_with("NAME"), "{plain}");
    }

    /// An empty registry still renders a hint rather than a bare header.
    #[test]
    fn registry_listing_empty_hint() {
        let out = render_registry_listing(&[], true);
        assert!(out.contains("daemon offline"), "{out}");
        assert!(out.contains("no programs"), "{out}");
    }

    fn webui_status(auth: &str, token: Option<&str>) -> crate::client::WebuiStatus {
        crate::client::WebuiStatus {
            enabled: true,
            serving: true,
            listen: "127.0.0.1:9877".to_string(),
            url: "http://127.0.0.1:9877".to_string(),
            auth: auth.to_string(),
            token: token.map(str::to_string),
        }
    }

    /// add-webui-launch-command 5.1: `open` follows `GET /v1/webui` — auto
    /// mode gets the bootstrap token, fixed mode does not, and a console that
    /// is not serving refuses to launch while printing the enable hint
    /// (shell keeps running; the caller turns the error into a message).
    #[test]
    fn open_follows_console_token_mode_and_refuses_when_down() {
        assert_eq!(
            crate::webui_open::shell_target(&webui_status("auto", Some("abc123"))).unwrap(),
            "http://127.0.0.1:9877?token=abc123"
        );
        assert_eq!(
            crate::webui_open::shell_target(&webui_status("token", Some("s3cr3t"))).unwrap(),
            "http://127.0.0.1:9877"
        );

        let mut down = webui_status("auto", None);
        down.serving = false;
        let hint = crate::webui_open::shell_target(&down).unwrap_err();
        assert!(hint.contains("webui not reachable at http://127.0.0.1:9877"));
        assert!(hint.contains("ak config --set webui.listen=127.0.0.1:9877"));
        assert!(hint.contains("ak config --reload"));

        // Daemon unreachable (no status at all): the same pre-existing hint,
        // built without any status.
        let hint = crate::webui_open::shell_hint(crate::webui_open::DEFAULT_WEBUI_URL);
        assert!(hint.contains("webui not reachable at http://127.0.0.1:9877"));
        assert!(hint.contains("ak config --reload"));
    }

    /// The `open` verb addresses the console from the control plane, so the
    /// config's `[webui]` section is irrelevant here: it launches whatever
    /// `/v1/webui` reported.
    #[test]
    fn open_uses_the_reported_listen_not_the_local_config() {
        let mut remote = webui_status("auto", Some("t"));
        remote.listen = "127.0.0.1:9999".to_string();
        remote.url = "http://127.0.0.1:9999".to_string();
        assert_eq!(
            crate::webui_open::shell_target(&remote).unwrap(),
            "http://127.0.0.1:9999?token=t"
        );
    }
}
