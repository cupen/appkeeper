// @vitest-environment happy-dom
//
// webui-overview-redesign 4.3: the health summary bar (webui-ui: 健康摘要条).
// Status counts cover the whole projection — standalone programs included, so
// the four counts always sum to the program total — plus the pending count and
// the system CPU / memory values with their 5-minute trend (placeholder, never
// a zero line, when the daemon has no history yet).

import { describe, expect, it } from 'vitest'
import { AkHealthSummary, pendingChangeCount, summarizeStates } from './health-summary.js'
import type { ProgramInfo, StatusDoc, SystemSeries } from '../lib/types.js'

function program(name: string, state: string, extra: Partial<ProgramInfo> = {}): ProgramInfo {
  return {
    app: 'demo',
    name,
    state,
    pid: 1,
    unhealthy: false,
    uptime_secs: 10,
    total_exits: 0,
    restart_backoff: 0,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: 1,
    mem_bytes: 1_048_576,
    log_rate: {
      out: { w1: 0, w10: 0, w60: 0, w300: 0 },
      err: { w1: 0, w10: 0, w60: 0, w300: 0 },
    },
    command: 'sleep 300',
    args: [],
    work_dir: '',
    ...extra,
  }
}

function doc(programs: ProgramInfo[]): StatusDoc {
  return {
    daemon: {
      version: '0.1.0',
      build: {
        git_commit: '02d37e02dedc',
        built_at: '2026-01-01T00:00:00Z',
        target: 'x86_64-unknown-linux-gnu',
        rustc: 'rustc 1.90.0 (0000000 2026-01-01)',
      },
      socket: '/tmp/ak.sock',
      port: 9877,
      apps: 1,
      system: { cpu_percent: 12.5, mem_used_bytes: 2_147_483_648, mem_total_bytes: 8_589_934_592 },
      monitor_interval: 1,
      uptime_secs: 90,
      config_source: '/tmp/appkeeper.toml',
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
    programs,
  }
}

function series(): SystemSeries {
  return { ts: [1_000, 2_000, 3_000], cpu: [1, null, 3], mem_used: [1, 2, 3], mem_total: [9, 9, 9] }
}

describe('summarizeStates (webui-ui: 健康摘要条)', () => {
  it('counts fatal and backoff programs (异常一眼可见)', () => {
    const counts = summarizeStates([program('a', 'fatal'), program('b', 'backoff')])
    expect(counts).toEqual({ running: 0, backoff: 1, exited: 0, fatal: 1 })
  })

  it('folds transitional states into the state they are heading for', () => {
    expect(summarizeStates([program('a', 'starting'), program('b', 'stopping')])).toEqual({
      running: 2,
      backoff: 0,
      exited: 0,
      fatal: 0,
    })
  })

  it('counts standalone programs and sums to the program total', () => {
    const programs = [
      program('web', 'running'),
      program('worker', 'running'),
      program('job', 'backoff'),
      program('cron', 'fatal'),
      program('idle', 'exited'),
      program('off', 'stopped'),
      program('adhoc', 'running', { app: '', standalone: true }),
      program('weird', 'unknown-slug'),
    ]
    const counts = summarizeStates(programs)
    expect(counts).toEqual({ running: 3, backoff: 1, exited: 3, fatal: 1 })
    const total = counts.running + counts.backoff + counts.exited + counts.fatal
    expect(total).toBe(programs.length)
  })

  it('counts every pending change kind', () => {
    expect(
      pendingChangeCount({
        programs: [{ app: 'demo', program: 'web', running: true }],
        apps_added: ['new'],
        apps_removed: ['old'],
        daemon_hints: ['hint'],
        errors: [],
      }),
    ).toBe(4)
    expect(pendingChangeCount(null)).toBe(0)
  })
})

describe('ak-health-summary element', () => {
  const programs = [
    program('web', 'running'),
    program('worker', 'starting'),
    program('job', 'backoff'),
    program('cron', 'fatal'),
    program('adhoc', 'running', { app: '', standalone: true }),
  ]

  it('renders the four status counts as Chinese labels plus the pending count', async () => {
    const el = document.createElement('ak-health-summary') as AkHealthSummary
    el.doc = doc(programs)
    el.system = series()
    document.body.appendChild(el)
    await el.updateComplete

    const counts = [...el.shadowRoot!.querySelectorAll('.count')]
    expect(counts.map((c) => c.getAttribute('data-bucket'))).toEqual([
      'running',
      'backoff',
      'exited',
      'fatal',
    ])
    expect(counts.map((c) => c.querySelector('.n')!.textContent)).toEqual(['3', '1', '0', '1'])
    expect(el.shadowRoot!.textContent).toContain('运行中')
    expect(el.shadowRoot!.textContent).toContain('退避中')
    expect(el.shadowRoot!.textContent).toContain('已退出')
    expect(el.shadowRoot!.textContent).toContain('故障')
    expect(el.shadowRoot!.querySelector('.pending .n')!.textContent).toBe('0')
    el.remove()
  })

  it('shows the system values and draws the trend from history', async () => {
    const el = document.createElement('ak-health-summary') as AkHealthSummary
    el.doc = doc(programs)
    el.system = series()
    document.body.appendChild(el)
    await el.updateComplete

    expect(el.shadowRoot!.textContent).toContain('12.5%')
    expect(el.shadowRoot!.textContent).toContain('2.0 GiB / 8.0 GiB')
    const sparks = [...el.shadowRoot!.querySelectorAll('ak-sparkline')]
    expect(sparks).toHaveLength(2)
    for (const s of sparks) {
      expect(s.getAttribute('data-empty')).toBe('false')
      expect(Number(s.getAttribute('data-points'))).toBe(3)
    }
    el.remove()
  })

  it('shows the trend placeholder when the daemon has no history yet (无历史时不伪造)', async () => {
    const el = document.createElement('ak-health-summary') as AkHealthSummary
    el.doc = doc(programs)
    el.system = null
    document.body.appendChild(el)
    await el.updateComplete

    for (const s of el.shadowRoot!.querySelectorAll('ak-sparkline')) {
      expect(s.getAttribute('data-empty')).toBe('true')
    }
    // No fabricated zero line: neither sparkline renders an SVG path.
    expect(el.shadowRoot!.querySelectorAll('path.line')).toHaveLength(0)
    el.remove()
  })

  it('keeps the count words neutral and never upper-cases labels (webui-visual-system)', () => {
    const cssText = (AkHealthSummary.styles as unknown as { cssText: string }).cssText
    expect(cssText).not.toMatch(/text-transform:\s*uppercase/)
    expect(cssText).toContain('var(--ak-fs-xl)')
    // Status colour lives on the indicator dot only.
    expect(cssText).toMatch(/\.count \.k[^}]*var\(--ak-text-dim\)/)
    expect(cssText).toContain('var(--ak-status-failed)')
  })
})
