// @vitest-environment happy-dom
/**
 * webui-visual-system: 图标体系 — every icon must render as a real SVG graph
 * in the document (a child node with a drawing instruction), never as an
 * empty element left behind by a binding that silently degraded, and no
 * component may fall back to a Unicode character glyph.
 */

import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { nothing, render, type TemplateResult } from 'lit'
import { ICON_NAMES, STATUS_ICON_PX, icon, statusIcon } from './icons.js'

const SLUGS = ['running', 'starting', 'stopping', 'backoff', 'exited', 'stopped', 'fatal']

function draw(tpl: unknown): HTMLElement {
  const host = document.createElement('div')
  render(tpl as TemplateResult, host)
  return host
}

/** A truly rendered icon: an <svg> with at least one graphical child. */
function expectRealGraphic(host: HTMLElement, label: string): SVGElement {
  const svg = host.querySelector('svg')
  expect(svg, `${label}: no <svg> rendered`).toBeTruthy()
  expect(svg!.childElementCount, `${label}: <svg> has no children`).toBeGreaterThan(0)
  // The child carries a drawing instruction, not just an empty placeholder.
  const drawn = [...svg!.children].some(
    (node) =>
      node.hasAttribute('d') ||
      node.hasAttribute('points') ||
      node.hasAttribute('x1') ||
      node.hasAttribute('x') ||
      node.hasAttribute('cx'),
  )
  expect(drawn, `${label}: <svg> children carry no drawing data`).toBe(true)
  return svg!
}

describe('statusIcon', () => {
  it('renders a real 12px graphic for every lifecycle slug', () => {
    for (const slug of SLUGS) {
      const svg = expectRealGraphic(draw(statusIcon(slug)), slug)
      expect(svg.getAttribute('width')).toBe(String(STATUS_ICON_PX))
      expect(svg.getAttribute('height')).toBe(String(STATUS_ICON_PX))
      // Decorative: the word (inside the badge) carries the meaning.
      expect(svg.getAttribute('aria-hidden')).toBe('true')
    }
  })

  it('draws a distinct silhouette per slug (greyscale survives)', () => {
    const shapes = new Set(SLUGS.map((slug) => draw(statusIcon(slug)).querySelector('svg')!.innerHTML))
    expect(shapes.size).toBe(SLUGS.length)
  })

  it('returns nothing for an unknown slug', () => {
    expect(statusIcon('queued')).toBe(nothing)
    expect(statusIcon('mystery-state')).toBe(nothing)
    expect(draw(statusIcon('mystery-state')).querySelector('svg')).toBeNull()
  })
})

describe('icon set', () => {
  it('renders a visible graphic for every named icon', () => {
    for (const name of ICON_NAMES) {
      const host = draw(icon(name))
      const svg = expectRealGraphic(host, name)
      expect(svg.childElementCount, name).toBeGreaterThan(0)
    }
  })

  it('covers the glyphs the console needs (no Unicode stand-ins left)', () => {
    for (const name of [
      'app',
      'chevron-down',
      'chevron-right',
      'chevrons-left',
      'chevrons-right',
      'more',
      'close',
      'arrow-up',
      'arrow-down',
      'copy',
      'download',
      'refresh',
      'follow',
      'skip',
      'play',
      'restart',
      'stop',
      'cog',
    ]) {
      expect(ICON_NAMES, name).toContain(name)
      expectRealGraphic(draw(icon(name)), name)
    }
  })

  it('returns nothing for an unknown name', () => {
    expect(icon('does-not-exist')).toBe(nothing)
  })
})

// -- webui-visual-system: 图标全部来自内联 SVG，MUST NOT 以字符充当 ---------

/** Characters the spec bans as icons (webui-visual-system: 图标体系). */
const BANNED_GLYPHS = ['▸', '▾', '⋯', '✕', '✖', '↑', '↓', '▶', '⟳', '■', '⚙', '▤', '⏭', '↻', '◌', '◍', '⏹', '•']

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = join(dir, entry.name)
    if (entry.isDirectory()) return sourceFiles(full)
    if (!entry.name.endsWith('.ts') || entry.name.endsWith('.test.ts')) return []
    return [full]
  })
}

describe('no character glyphs as icons', () => {
  const here = dirname(fileURLToPath(import.meta.url))
  const roots = [join(here, '..', 'components'), join(here, '..', 'views'), join(here, '..', 'lib')]

  it('ships no banned Unicode glyph in component, view or lib sources', () => {
    const offenders: string[] = []
    for (const file of roots.flatMap(sourceFiles)) {
      const text = readFileSync(file, 'utf8')
      for (const glyph of BANNED_GLYPHS) {
        if (text.includes(glyph)) offenders.push(`${file.replace(here, '.')}: ${glyph}`)
      }
    }
    expect(offenders, `banned glyphs must be inline SVGs: ${offenders.join(', ')}`).toEqual([])
  })
})
