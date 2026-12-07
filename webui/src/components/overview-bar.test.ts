// @vitest-environment happy-dom
//
// refine-webui-visual-actions 5.5 / webui-visual-system: 顶栏指标完整显示 —
// at the 1120px breakpoint the overview bar folds to two rows and every metric
// value keeps its natural width; only the config path may ellipsise, and the
// refresh selector is never pushed out of view.

import { describe, expect, it } from 'vitest'
import { AkOverviewBar } from './overview-bar.js'

function css(): string {
  return (AkOverviewBar.styles as unknown as { cssText: string }).cssText
}

describe('overview bar layout (webui-visual-system: 顶栏指标完整显示)', () => {
  it('folds to two rows below 1120px without squeezing any metric', () => {
    const text = css()
    // The >=1120px layout stays a single row.
    expect(text).toMatch(
      /grid-template-areas:\s*'config uptime monitor cpu mem refresh'/,
    )
    // The mid-width layout is two rows; the refresh control sits inside row 2
    // (it used to span both rows and could be pushed to the edge).
    expect(text).toMatch(
      /@media \(max-width: 1119\.98px\)[\s\S]{0,400}grid-template-areas:\s*'config uptime monitor'\s*'cpu mem refresh'/,
    )
    // Row 2 mixes one stretchy CPU track with content-sized memory/refresh
    // tracks, so neither the memory reading nor the refresh selector is ever
    // allowed to shrink below its content.
    expect(text).toMatch(
      /@media \(max-width: 1119\.98px\)[\s\S]{0,600}grid-template-columns:\s*minmax\(0, 1fr\) max-content max-content/,
    )
  })

  it('never ellipsises a metric value (only the config path truncates)', () => {
    const text = css()
    // The generic value cell keeps its content width and no ellipsis.
    expect(text).toMatch(/\.item \.v\s*\{[^}]*white-space:\s*nowrap/)
    expect(text).not.toMatch(/\.item \.v\s*\{[^}]*text-overflow:\s*ellipsis/)
    // Only `.config .v` is allowed to truncate — a path is not a metric.
    expect(text).toMatch(/\.config \.v\s*\{[^}]*text-overflow:\s*ellipsis/)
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

  it('folds to two columns and five complete rows below 720px (webui-visual-system: 窄屏指标完整)', () => {
    const text = css()
    // Every row declares exactly the two cells the template defines, so the
    // declaration is valid (the old one-cell `'config'` first row was dropped
    // wholesale, silently falling back to the wide three-column layout).
    expect(text).toMatch(
      /@media \(max-width: 719\.98px\)[\s\S]{0,400}grid-template-areas:\s*'config config'\s*'uptime monitor'\s*'cpu cpu'\s*'mem mem'\s*'refresh refresh'/,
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
