/**
 * Client-side mirror of the daemon's shared status projection (server.rs).
 * Field names/semantics MUST stay identical to the Rust serde structs —
 * JSON (REST) and MessagePack (WS) both decode into these types.
 *
 * Metric fields (cpu_percent / mem_bytes / log_rate / system) are nullable:
 * `null` means "no data yet" (not running / first sample / sampler gone) and
 * must render as a placeholder, never as 0.
 */

export interface StreamRate {
  w1: number
  w10: number
  w60: number
  w300: number
}

export interface LogRates {
  out: StreamRate
  err: StreamRate
}

export interface SystemMetrics {
  cpu_percent: number | null
  mem_used_bytes: number
  mem_total_bytes: number
}

/** Points retained per metrics series (5 minutes at the 1 Hz cadence). */
export const HISTORY_POINTS = 300

/**
 * One program's metrics series over the retained window (src/metrics.rs).
 * Columnar: `ts`/`log_ts` are ascending epoch-ms timestamps, and a `null`
 * value is a point that was not sampled — render a placeholder, never 0. The
 * log series is aligned independently of the resource series because a restart
 * clears it while the resource series keeps its points.
 */
export interface ProgramSeries {
  name: string
  ts: number[]
  cpu: (number | null)[]
  mem: (number | null)[]
  log_ts: number[]
  out: (number | null)[]
  err: (number | null)[]
}

/** System metrics series (no per-program name). */
export interface SystemSeries {
  ts: number[]
  cpu: (number | null)[]
  mem_used: number[]
  mem_total: number[]
}

/**
 * The retained metrics history: `GET /api/metrics/history` (JSON) and the
 * `METRICS_HISTORY` / `METRICS_SAMPLE` WS frames (MessagePack) carry this one
 * shape. `seq` is the sampling tick counter; a SAMPLE frame carries only the
 * new points.
 */
export interface MetricsHistoryDoc {
  seq: number
  step_ms: number
  system: SystemSeries
  programs: ProgramSeries[]
}

/** Build identity of the running binary (server: server.rs BuildInfo). */
export interface BuildInfo {
  /** Short git hash, `-dirty` when tracked files were modified. */
  git_commit: string
  /** RFC 3339 UTC build timestamp. */
  built_at: string
  /** Cargo target triple. */
  target: string
  /** `rustc --version` output. */
  rustc: string
}

export interface DaemonInfo {
  version: string
  /** Build identity of this binary (show-build-version D2). */
  build: BuildInfo
  port: number
  /** Control endpoint (socket path / pipe name) the daemon serves. */
  socket: string
  apps: number
  system: SystemMetrics
  monitor_interval: number
  uptime_secs: number
  config_source: string
  /** Global default byte budget for each program's shared out+err log buffer. */
  log_buffer_bytes: number
}

/**
 * One declared custom action as it appears in the projection (control-plane
 * spec: 程序投影的动作清单). `command` is the template exactly as declared —
 * variables are substituted only at spawn time — and `timeout` is the
 * effective timeout in seconds.
 */
export interface ProgramActionInfo {
  name: string
  command: string
  timeout: number
}

export interface ProgramInfo {
  /** Owning app name (identity); empty for a standalone program (never forged). */
  app: string
  /** `[app] desc` of the owning app (may span lines); display only. */
  description?: string | null
  /**
   * The program's own description (`[program.<name>] desc`; an older standalone
   * record's `[app] desc` counts as declared). Display rule: show this, falling
   * back to `description` (unify-name-desc D3).
   */
  program_desc?: string | null
  name: string
  /**
   * True for an `app_dir/adhoc/` run product, which belongs to no app
   * (add-standalone-programs D7). Additive field: absent means false.
   */
  standalone?: boolean
  /**
   * Effective in-memory log-buffer byte budget for this program (includes
   * `log.buffer_size` overrides). Additive: older payloads may omit it.
   */
  log_buffer_bytes?: number
  state: string
  pid: number | null
  unhealthy: boolean
  uptime_secs: number
  total_exits: number
  restart_backoff: number
  last_exit: string | null
  /**
   * Structured last-exit information (control-plane spec: 退出信息结构化).
   * Exactly one of `last_exit_code` / `last_exit_signal` is non-null after an
   * observed exit; all three are null before the first one and after a run
   * attempt that produced no child (`last_exit_error` is set instead).
   * Additive fields: older payloads may omit them entirely.
   */
  last_exit_code?: number | null
  last_exit_signal?: number | null
  /** Duration of the last observed run in seconds. */
  last_exit_duration_secs?: number | null
  /** Daemon-authored failure reason when the last attempt produced no child. */
  last_exit_error?: string | null
  /** Declared custom actions, sorted by name (empty/absent when none). */
  actions?: ProgramActionInfo[]
  fatal_reason: string | null
  wait_reason: string | null
  cpu_percent: number | null
  mem_bytes: number | null
  log_rate: LogRates
  /** Declared command and args (detail display). */
  command: string
  args: string[]
  /** Working directory (empty = inherited). */
  work_dir: string
  /** App config file path (run-daemon-first D7; additive, may be absent). */
  config_path?: string | null
  /** Health positively confirmed (run-daemon-first D6; additive). */
  health_confirmed?: boolean
}

/**
 * Whether a projected program is a standalone record: it has no owning app.
 * `standalone` is the authoritative flag; an empty `app` also means no app
 * (older payloads may omit the flag).
 */
export function isStandalone(p: Pick<ProgramInfo, 'app' | 'standalone'>): boolean {
  return p.standalone === true || p.app === ''
}

export interface PendingProgram {
  app: string
  program: string
  running: boolean
}

/** Detected-but-not-applied config changes (server: supervisor::PendingDoc). */
export interface PendingDoc {
  programs: PendingProgram[]
  apps_added: string[]
  apps_removed: string[]
  daemon_hints: string[]
  errors: string[]
}

export interface StatusDoc {
  daemon: DaemonInfo
  programs: ProgramInfo[]
  pending: PendingDoc
}

/**
 * Which host serves this console (`GET /api/mode`, add-dev-webui): `dev` is
 * the in-process `ak dev` host (no registry; logs are captured in memory and
 * served like the daemon's), `daemon` the normal supervisor. A probe failure
 * or an unknown value MUST be treated as `daemon` — the conservative default
 * that hides nothing.
 */
export type ConsoleMode = 'dev' | 'daemon'

/** Log stream direction (matches the server's stream byte). */
export type StreamId = 0 | 1

/** WS message type bytes (must match src/api.rs msg_type). */
export const MSG = {
  SNAPSHOT: 1,
  STATUS: 2,
  LOG: 3,
  HEARTBEAT: 4,
  ERROR: 5,
  LOG_GAP: 6,
  /** Full metrics window, sent once per connection after the snapshot. */
  METRICS_HISTORY: 7,
  /** One sampling tick: the newest point of every series. */
  METRICS_SAMPLE: 8,
} as const

/** Entries a log viewer renders: real lines, or an explicit loss marker. */
export type LogEntry = { kind: 'line'; text: string } | { kind: 'gap'; skipped: number }
