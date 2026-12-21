// @vitest-environment happy-dom
//
// refine-webui-visual-actions 5.5 / webui-visual-system: 顶栏指标完整显示 —
// at the 1120px breakpoint the overview bar folds to two rows and every metric
// value keeps its natural width; only the config path may ellipsise, and the
// refresh selector is never pushed out of view.

import { describe, expect, it } from 'vitest'
import { AkOverviewBar } from './overview-bar.js'
import type { ConsoleStore } from '../lib/store.js'
import type { StatusDoc, SystemSeries } from '../lib/types.js'

function css(): string {
  return (AkOverviewBar.styles as unknown as { cssText: string }).cssText
}

describe('overview bar layout (webui-visual-system: 顶栏指标完整显示)', () => {
  it('folds to two rows below 1120px without squeezing any metric', () => {
    const text = css()
    // The >=1120px layout stays a single row of five cells — no config cell
    // (brand-info-popup D6).
    expect(text).toMatch(/grid-template-areas:\s*'uptime monitor cpu mem refresh'/)
    // The mid-width layout is two rows: uptime/monitor, then cpu/mem/refresh.
    // The `.` spacer keeps both rows the same width so the declaration is valid.
    expect(text).toMatch(
      /@media \(max-width: 1119\.98px\)[\s\S]{0,500}grid-template-areas:\s*'uptime monitor \.'\s*'cpu mem refresh'/,
    )
    // Both metric labels size to content; only the refresh track stretches, so
    // neither a value nor the refresh selector shrinks below its content.
    expect(text).toMatch(
      /@media \(max-width: 1119\.98px\)[\s\S]{0,600}grid-template-columns:\s*max-content max-content minmax\(0, 1fr\)/,
    )
  })

  it('never ellipsises a metric value and carries no truncatable cell', () => {
    const text = css()
    // The generic value cell keeps its content width and no ellipsis.
    expect(text).toMatch(/\.item \.v\s*\{[^}]*white-space:\s*nowrap/)
    expect(text).not.toMatch(/\.item \.v\s*\{[^}]*text-overflow:\s*ellipsis/)
    // The config path left the bar entirely (brand-info-popup D6): no config
    // cell, no ellipsis rule, no grid track.
    expect(text).not.toContain('.config')
    expect(text).not.toMatch(/grid-template-areas:[^;]*config/)
  })

  it('keeps the refresh control visible with its own content width', () => {
    const text = css()
    // The control sizes to content and stays on the grid; no absolute
    // positioning or overflow clipping that could hide it.
    expect(text).toMatch(/\.refresh select\s*\{[^}]*height:\s*var\(--ak-control-h/)
    expect(text).not.toMatch(/\.refresh\s*\{[^}]*display:\s*none/)
    expect(text).not.toMatch(/\.refresh\s*\{[^}]*position:\s*absolute/)
  })

  it('renders the metric labels as Chinese words, not upper-cased English', () => {
    const text = css()
    expect(text).not.toMatch(/text-transform:\s*uppercase/)
    expect(text).toMatch(/\.item \.k\s*\{[^}]*font-size:\s*var\(--ak-fs-sm/)
    expect(text).toMatch(/\.item \.k\s*\{[^}]*color:\s*var\(--ak-text-dim\)/)
  })

  // -- fix-webui-detail-and-bar-layout 2.1 ---------------------------------

  it('folds to two columns and four complete rows below 720px (webui-visual-system: 窄屏指标完整)', () => {
    const text = css()
    // Every row declares exactly the two cells the template defines, so the
    // declaration is valid (a ragged row is dropped wholesale, silently
    // falling back to the wide three-column layout).
    expect(text).toMatch(
      /@media \(max-width: 719\.98px\)[\s\S]{0,400}grid-template-areas:\s*'uptime monitor'\s*'cpu cpu'\s*'mem mem'\s*'refresh refresh'/,
    )
    expect(text).toMatch(
      /@media \(max-width: 719\.98px\)[\s\S]{0,500}grid-template-columns:\s*minmax\(0, 1fr\) max-content/,
    )
  })

  it('never declares ragged grid-template-areas at any breakpoint (design D2)', () => {
    // A row whose cell count differs from its siblings invalidates the whole
    // declaration; assert every block is rectangular.
    const blocks = [...css().matchAll(/grid-template-areas:\s*((?:'[^']*'\s*)+)/g)]
    expect(blocks.length).toBeGreaterThanOrEqual(3)
    for (const [, raw] of blocks) {
      const rows = [...raw.matchAll(/'([^']*)'/g)].map(
        (m) => m[1]!.trim().split(/\s+/).length,
      )
      expect(new Set(rows).size).toBe(1)
    }
  })
})

// -- webui-overview-redesign 4.3: system trends in the bar ------------------

/** A daemon snapshot: the bar reads the system values from here. */
function doc(): StatusDoc {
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
    programs: [],
  }
}

function series(): SystemSeries {
  return { ts: [1_000, 2_000], cpu: [1, null], mem_used: [1, 2], mem_total: [9, 9] }
}

/** Stub store: the bar only reads the snapshot + the metrics window. */
function bar(history: SystemSeries | null) {
  const store = {
    getSnapshot: () => ({ doc: doc(), transport: 'live' as const, mode: 'daemon' as const }),
    subscribe: () => () => {},
    start: () => {},
    metrics: history === null ? null : { seq: 2, step_ms: 1_000, system: history, programs: [] },
    flash: null,
  } as unknown as ConsoleStore
  const el = document.createElement('ak-overview-bar') as AkOverviewBar
  el.store = store
  document.body.appendChild(el)
  return el
}

// -- webui-brand-info-popup 3.3: five cells, no config source ---------------

describe('overview bar cells (brand-info-popup 3.3)', () => {
  it('renders only uptime, monitor, system CPU/memory and refresh', async () => {
    const el = bar(series())
    await el.updateComplete
    const barEl = el.shadowRoot!.querySelector('.bar')!
    const items = [...barEl.querySelectorAll('.item')].map((i) => i.className)
    expect(items).toEqual(['item uptime', 'item monitor', 'item cpu', 'item mem'])
    // The refresh control is the fifth cell.
    expect(barEl.querySelector('ak-select.refresh')).not.toBeNull()
    // The config path lives in the info popup, never in the bar.
    const text = el.shadowRoot!.textContent!.replace(/\s+/g, ' ')
    expect(text).not.toContain('/tmp/appkeeper.toml')
    expect(text).not.toContain('配置')
    expect(barEl.querySelector('[title]')).toBeNull()
    el.remove()
  })
})

describe('overview bar system trends (webui-overview-redesign 4.3)', () => {
  it('draws the system CPU and memory trend from the retained history', async () => {
    const el = bar(series())
    await el.updateComplete
    const cpu = el.shadowRoot!.querySelector('.item.cpu ak-sparkline')!
    const mem = el.shadowRoot!.querySelector('.item.mem ak-sparkline')!
    expect(cpu.getAttribute('data-empty')).toBe('false')
    expect(cpu.getAttribute('data-points')).toBe('2')
    expect(mem.getAttribute('data-empty')).toBe('false')
    // The values themselves stay readable text next to the decoration.
    expect(el.shadowRoot!.textContent).toContain('12.5%')
    expect(el.shadowRoot!.textContent).toContain('2.0 GiB / 8.0 GiB')
    el.remove()
  })

  it('shows a placeholder — never a zero line — without history (无历史时不伪造)', async () => {
    const el = bar(null)
    await el.updateComplete
    for (const spark of el.shadowRoot!.querySelectorAll('ak-sparkline')) {
      expect(spark.getAttribute('data-empty')).toBe('true')
      expect(spark.shadowRoot!.querySelector('path.line')).toBeNull()
      expect(spark.shadowRoot!.textContent).toContain('无历史')
    }
    // The metric values are still there: only the trend is unavailable.
    expect(el.shadowRoot!.textContent).toContain('12.5%')
    el.remove()
  })

  it('hides the decorative trends below 900px instead of squeezing a value', () => {
    const text = css()
    expect(text).toMatch(/@media \(max-width: 899\.98px\)[\s\S]{0,200}\.bar ak-sparkline \{\s*display: none/)
    // The old decorative meter is gone (replaced by the real trend line).
    expect(text).not.toContain('.meter')
  })
})
