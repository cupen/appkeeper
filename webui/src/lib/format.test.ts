import { describe, expect, it } from 'vitest'
import {
  formatBytes,
  formatDurationMs,
  formatLastExit,
  formatPercent,
  formatRate,
  formatUptime,
  formatWindow,
  stateGlyph,
  stateLabel,
} from './format.js'

describe('format', () => {
  it('never fakes 0 for missing data', () => {
    expect(formatBytes(null)).toBe('—')
    expect(formatPercent(undefined)).toBe('—')
    expect(formatRate(null)).toBe('—')
    expect(formatUptime(null)).toBe('—')
  })

  it('humanizes byte sizes', () => {
    expect(formatBytes(0)).toBe('0 B')
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(2048)).toBe('2.0 KiB')
    expect(formatBytes(5 * 1024 * 1024)).toBe('5.0 MiB')
    expect(formatBytes(3.3 * 1024 ** 3)).toBe('3.3 GiB')
    expect(formatBytes(2.5 * 1024 ** 4)).toBe('2.5 TiB')
  })

  it('formats percentages with one decimal', () => {
    expect(formatPercent(0)).toBe('0.0%')
    expect(formatPercent(37.44)).toBe('37.4%')
    expect(formatPercent(100)).toBe('100.0%')
  })

  it('formats rates', () => {
    expect(formatRate(0)).toBe('0/s')
    expect(formatRate(5.25)).toBe('5.3/s')
    expect(formatRate(48123)).toBe('48,123/s')
  })

  it('formats uptimes in coarse units', () => {
    expect(formatUptime(0.4)).toBe('0s')
    expect(formatUptime(3.14)).toBe('3.1s')
    expect(formatUptime(65)).toBe('1m 5s')
    expect(formatUptime(3600 * 2 + 60)).toBe('2h 1m')
    expect(formatUptime(86400 + 3661)).toBe('1d 1h 1m')
  })

  it('formats rate windows', () => {
    expect(formatWindow(1)).toBe('1s')
    expect(formatWindow(10)).toBe('10s')
    expect(formatWindow(60)).toBe('1m')
    expect(formatWindow(300)).toBe('5m')
  })

  it('formats action durations (ms below a second, seconds above)', () => {
    expect(formatDurationMs(12)).toBe('12ms')
    expect(formatDurationMs(999)).toBe('999ms')
    expect(formatDurationMs(1500)).toBe('1.5s')
    expect(formatDurationMs(Number.NaN)).toBe('—')
  })

  it('renders the last exit as readable text from the structured fields', () => {
    // Exit code: the code plus how long that run lasted; never the raw string.
    expect(formatLastExit({ last_exit_code: 0, last_exit_duration_secs: 4.5 })).toBe(
      '退出码 0（运行 4.5s）',
    )
    expect(formatLastExit({ last_exit_code: 3 })).toBe('退出码 3')
    // Signal death: the signal number and its name.
    expect(formatLastExit({ last_exit_signal: 9, last_exit_duration_secs: 2 })).toBe(
      '终止信号 9（SIGKILL）（运行 2.0s）',
    )
    expect(formatLastExit({ last_exit_signal: 31 })).toBe('终止信号 31')
    // A failed start shows the daemon's reason verbatim, even if an older
    // code/signal were still around.
    expect(
      formatLastExit({
        last_exit_error: 'spawn error: no such file or directory',
        last_exit_code: 3,
      }),
    ).toBe('spawn error: no such file or directory')
    expect(formatLastExit({ last_exit_error: '  ' })).toBeNull()
    // No structured value: no last-exit notice. The raw `last_exit` string is
    // never parsed for it.
    expect(
      formatLastExit({ last_exit_code: null, last_exit_duration_secs: null }),
    ).toBeNull()
    expect(formatLastExit({})).toBeNull()
  })

  it('gives every lifecycle state a distinct glyph', () => {
    const states = ['starting', 'running', 'stopping', 'backoff', 'exited', 'stopped', 'fatal']
    const glyphs = new Set(states.map(stateGlyph))
    expect(glyphs.size).toBe(states.length)
    expect(stateGlyph('unknown-state')).toBe('•')
  })

  it('maps every lifecycle state to its Chinese word', () => {
    expect(stateLabel('running')).toBe('运行中')
    expect(stateLabel('starting')).toBe('启动中')
    expect(stateLabel('stopping')).toBe('停止中')
    expect(stateLabel('backoff')).toBe('退避中')
    expect(stateLabel('exited')).toBe('已退出')
    expect(stateLabel('stopped')).toBe('已停止')
    expect(stateLabel('fatal')).toBe('故障')
  })

  it('passes unknown slugs through unchanged (never empty)', () => {
    expect(stateLabel('queued')).toBe('queued')
    expect(stateLabel('unheard-of')).toBe('unheard-of')
    expect(stateLabel('')).toBe('')
  })
})
