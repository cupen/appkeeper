/**
 * Display formatting helpers. Pure functions — every one is trivially
 * testable and none touch the DOM.
 */

/** 1234567 → "1.2 MiB"; null/undefined → "—" (never fake 0). */
export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || Number.isNaN(bytes)) return '—'
  if (bytes < 1024) return `${bytes} B`
  const units = ['KiB', 'MiB', 'GiB', 'TiB']
  let value = bytes / 1024
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit++
  }
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`
}

/** 12.34 → "12.3%"; null → "—" (no data is not 0%). */
export function formatPercent(pct: number | null | undefined): string {
  if (pct === null || pct === undefined || Number.isNaN(pct)) return '—'
  return `${pct.toFixed(1)}%`
}

/** Lines-per-second; null → "—". Values ≥ 1000 lose the decimals. */
export function formatRate(linesPerSec: number | null | undefined): string {
  if (linesPerSec === null || linesPerSec === undefined || Number.isNaN(linesPerSec)) return '—'
  if (linesPerSec >= 1000) return `${Math.round(linesPerSec).toLocaleString()}/s`
  if (linesPerSec === 0) return '0/s'
  return `${linesPerSec.toFixed(1)}/s`
}

/** 65.4 → "1m 5s"; 0 → "0s". Small seconds keep one decimal under 10s. */
export function formatUptime(secs: number | null | undefined): string {
  if (secs === null || secs === undefined || Number.isNaN(secs)) return '—'
  if (secs < 1) return '0s'
  if (secs < 10) return `${secs.toFixed(1)}s`
  const total = Math.floor(secs)
  const d = Math.floor(total / 86400)
  const h = Math.floor((total % 86400) / 3600)
  const m = Math.floor((total % 3600) / 60)
  const s = total % 60
  const parts: string[] = []
  if (d > 0) parts.push(`${d}d`)
  if (h > 0) parts.push(`${h}h`)
  if (m > 0) parts.push(`${m}m`)
  if (parts.length === 0 || (d === 0 && h === 0 && s > 0)) parts.push(`${s}s`)
  return parts.join(' ')
}

/** Window seconds → short label ("10s", "1m", "5m"). */
export function formatWindow(secs: number): string {
  if (secs < 60) return `${secs}s`
  if (secs < 3600) return `${secs / 60}m`
  return `${secs / 3600}h`
}

/** Action duration: milliseconds below one second, seconds above. */
export function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '—'
  if (ms < 1000) return `${Math.round(ms)}ms`
  return `${(ms / 1000).toFixed(1)}s`
}

/** Common POSIX signal names for the readable last-exit text. */
const SIGNAL_NAMES: Record<number, string> = {
  1: 'SIGHUP',
  2: 'SIGINT',
  3: 'SIGQUIT',
  6: 'SIGABRT',
  9: 'SIGKILL',
  13: 'SIGPIPE',
  15: 'SIGTERM',
}

/**
 * Readable "last exit" sentence (webui-ui: 上次退出以可读文案呈现). Uses only
 * the structured `last_exit_*` fields — the raw `last_exit` status string is
 * locale-dependent and never parsed (design D5). A failed start reports the
 * daemon-authored reason verbatim; otherwise the sentence names the exit code
 * or terminating signal plus how long that run lasted.
 *
 * Returns `null` when none of the four fields carries anything.
 */
export function formatLastExit(p: {
  last_exit_code?: number | null
  last_exit_signal?: number | null
  last_exit_duration_secs?: number | null
  last_exit_error?: string | null
}): string | null {
  const error = p.last_exit_error?.trim()
  if (error) return error
  const suffix = formatRunDuration(p.last_exit_duration_secs)
  if (p.last_exit_code !== null && p.last_exit_code !== undefined) {
    return `退出码 ${p.last_exit_code}${suffix}`
  }
  if (p.last_exit_signal !== null && p.last_exit_signal !== undefined) {
    const name = SIGNAL_NAMES[p.last_exit_signal]
    return `终止信号 ${p.last_exit_signal}${name ? `（${name}）` : ''}${suffix}`
  }
  return null
}

/** "（运行 4.5s）" below ten seconds, whole seconds above; empty when absent. */
function formatRunDuration(secs: number | null | undefined): string {
  if (secs === null || secs === undefined || !Number.isFinite(secs) || secs < 0) return ''
  const shown = secs < 10 ? secs.toFixed(1) : String(Math.round(secs))
  return `（运行 ${shown}s）`
}

/** A label for the backend lifecycle states (glyph + word, a11y). */
export function stateGlyph(state: string): string {
  switch (state) {
    case 'running':
      return '▶'
    case 'starting':
      return '◌'
    case 'stopping':
      return '◍'
    case 'backoff':
      return '↻'
    case 'exited':
      return '■'
    case 'stopped':
      return '⏹'
    case 'fatal':
      return '✖'
    default:
      return '•'
  }
}

/**
 * Chinese word for a lifecycle slug (webui-ui: 状态展示). The vocabulary is
 * shared by the status badge, the sidebar tooltip/accessible name and the
 * tables, so the same state always reads the same way. Unknown slugs pass
 * through unchanged — never render an empty state.
 */
const STATE_LABELS: Record<string, string> = {
  running: '运行中',
  starting: '启动中',
  stopping: '停止中',
  backoff: '退避中',
  exited: '已退出',
  stopped: '已停止',
  fatal: '故障',
}

export function stateLabel(state: string): string {
  return STATE_LABELS[state] ?? state
}
