// @vitest-environment happy-dom
//
// webui-overview-redesign 4.1: the sparkline's three contracts — no history
// shows a placeholder (never a zero line), a null sample breaks the line, and
// the drawing takes its colours from the theme tokens. Geometry is unit-tested
// through the pure projection so the numbers are exact, not eyeballed.

import { describe, expect, it } from 'vitest'
import { AkSparkline, SPARK_INLINE, SPARK_LARGE, sparkGeometry } from './sparkline.js'

describe('sparkGeometry (webui-overview-redesign D8)', () => {
  it('draws nothing without history', () => {
    const g = sparkGeometry([], [])
    expect(g.d).toBe('')
    expect(g.areas).toEqual([])
    expect(g.points).toBe(0)
    expect(g.spanMs).toBe(0)
  })

  it('draws nothing when every sample is null (no fabricated zero line)', () => {
    const g = sparkGeometry([null, null, null], [1_000, 2_000, 3_000])
    expect(g.d).toBe('')
    expect(g.areas).toEqual([])
    // The points still count: the series exists, it just has no values yet.
    expect(g.points).toBe(3)
  })

  it('breaks the line on a null gap instead of bridging the restart', () => {
    // 1 → null → 3: the program restarted, so the two sides must not connect.
    const g = sparkGeometry([1, null, 3], [1_000, 2_000, 3_000])
    expect(g.d.match(/M/g)).toHaveLength(2)
    // The right side starts at the *last* sample, not one step after the gap.
    expect(g.d).toContain('M96 3')
  })

  it('keeps a lone sample visible as a dot', () => {
    const g = sparkGeometry([42], [1_000])
    expect(g.d).toBe('M48 10 l0.01 0')
    expect(g.areas).toEqual([])
  })

  it('centres a constant series instead of gluing it to the baseline', () => {
    const g = sparkGeometry([5, 5, 5], [1_000, 2_000, 3_000])
    expect(g.d).toBe('M0 10 L48 10 L96 10')
    // The area closes on the box bottom, not on the line.
    expect(g.areas[0]).toContain('L96 20 L0 20 Z')
  })

  it('maps the value range onto the padded box and the samples onto x', () => {
    const g = sparkGeometry([0, 10], [1_000, 4_000])
    // max → top padding, min → bottom padding (height 20, padding 3).
    expect(g.d).toBe('M0 17 L96 3')
    expect(g.spanMs).toBe(3_000)
  })

  it('scales to the large detail variant', () => {
    const g = sparkGeometry([0, 10], [1_000, 2_000], SPARK_LARGE)
    expect(g.d).toBe('M0 36 L200 4')
  })
})

function mount(values: (number | null)[], ts: number[] = [], variant?: 'inline' | 'large') {
  const el = document.createElement('ak-sparkline') as AkSparkline
  el.values = values
  el.ts = ts
  if (variant) el.variant = variant
  document.body.appendChild(el)
  return el
}

describe('ak-sparkline element', () => {
  it('shows a placeholder when there is no history (webui-ui: 无历史显示占位)', async () => {
    localStorage.clear()
    const el = mount([])
    await el.updateComplete
    expect(el.getAttribute('data-empty')).toBe('true')
    expect(el.getAttribute('data-points')).toBe('0')
    expect(el.shadowRoot!.querySelector('svg')).toBeNull()
    expect(el.shadowRoot!.textContent).toContain('无历史')
    el.remove()
  })

  it('shows the placeholder for an all-null series, not a zero line', async () => {
    const el = mount([null, null], [1_000, 2_000])
    await el.updateComplete
    expect(el.getAttribute('data-empty')).toBe('true')
    expect(el.shadowRoot!.querySelector('path.line')).toBeNull()
    el.remove()
  })

  it('renders a decorative, non-empty path and exposes the cadence hooks', async () => {
    const el = mount([1, 2, 3], [1_000, 2_000, 3_000])
    await el.updateComplete
    const svg = el.shadowRoot!.querySelector('svg')!
    expect(svg.getAttribute('aria-hidden')).toBe('true')
    const line = el.shadowRoot!.querySelector('path.line')!
    expect(line.getAttribute('d')).toBe('M0 17 L48 10 L96 3')
    expect(el.shadowRoot!.querySelectorAll('path.area')).toHaveLength(1)
    expect(el.getAttribute('data-empty')).toBe('false')
    expect(el.getAttribute('data-points')).toBe('3')
    expect(el.getAttribute('data-span-ms')).toBe('2000')
    el.remove()
  })

  it('renders the larger box for the detail panel variant', async () => {
    const el = mount([1, 2], [1_000, 2_000], 'large')
    await el.updateComplete
    const svg = el.shadowRoot!.querySelector('svg')!
    expect(svg.getAttribute('width')).toBe(String(SPARK_LARGE.width))
    expect(svg.getAttribute('height')).toBe(String(SPARK_LARGE.height))
    expect(svg.getAttribute('viewBox')).toBe('0 0 200 40')
    el.remove()
  })

  it('takes its colours from the theme tokens (webui-visual-system: 图标随主题取色)', () => {
    const cssText = (AkSparkline.styles as unknown as { cssText: string }).cssText
    expect(cssText).toContain('var(--ak-accent)')
    expect(cssText).toContain('var(--ak-text-dim)')
    // No hard-coded colour anywhere: both themes must read.
    expect(cssText).not.toMatch(/#[0-9a-fA-F]{3,6}\b/)
    expect(SPARK_INLINE.width).toBe(96)
    expect(SPARK_INLINE.height).toBe(20)
  })
})
