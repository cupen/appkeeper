// @vitest-environment node
//
// webui-visual-system: 文字对比度与标签语言 — every explanatory text token must
// clear WCAG AA (4.5:1) against every surface it can land on, in both themes.
//
// The check reads the real `tokens.css` rather than a copy, so a re-tuned hex
// value cannot drift away from the spec unnoticed. Dark is the `:root` block
// (the app default); light is the `:root:not(.wa-dark)` remap. Only colours
// are parsed: the geometry (type scale, control height) is theme-invariant and
// covered by its own assertions.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'

const here = dirname(fileURLToPath(import.meta.url))
const tokensCss = readFileSync(join(here, 'tokens.css'), 'utf8')

/** Extract `--name: #rrggbb;` declarations from one CSS block body. */
function hexTokens(block: string): Map<string, string> {
  const out = new Map<string, string>()
  for (const m of block.matchAll(/(--ak-[a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{6})\b/g)) {
    out.set(m[1]!, m[2]!.toLowerCase())
  }
  return out
}

/** The body of the first top-level rule whose selector matches `selector`. */
function ruleBody(selector: string): string {
  const idx = tokensCss.indexOf(`${selector} {`)
  expect(idx, `tokens.css is missing the ${selector} block`).toBeGreaterThanOrEqual(0)
  const start = tokensCss.indexOf('{', idx) + 1
  let end = start
  let depth = 1
  while (end < tokensCss.length && depth > 0) {
    const ch = tokensCss[end]
    if (ch === '{') depth++
    else if (ch === '}') depth--
    end++
  }
  return tokensCss.slice(start, end - 1)
}

const dark = hexTokens(ruleBody(':root'))
const lightOverrides = hexTokens(ruleBody(':root:not(.wa-dark)'))
/** Light re-maps only some colours; the rest fall through from `:root`. */
const light = new Map([...dark, ...lightOverrides])

const TEXT_TOKENS = [
  '--ak-text-bright',
  '--ak-text',
  '--ak-text-dim',
  '--ak-text-faint',
] as const

const SURFACE_TOKENS = [
  '--ak-bg',
  '--ak-surface',
  '--ak-surface-2',
  '--ak-surface-3',
  '--ak-well',
] as const

/**
 * Foregrounds used by icon-only / shape-only controls (the row-tail ⋯ trigger,
 * menu triggers, dialog close). The weakened default is the dim step; hover
 * and keyboard focus escalate through text/bright/accent. Non-text UI must
 * clear 3:1, not 4.5:1 (webui-visual-system: 图标与控件的非文字对比度).
 */
const ICON_FOREGROUNDS = [
  '--ak-text-dim',
  '--ak-text',
  '--ak-text-bright',
  '--ak-accent',
  '--ak-accent-hover',
] as const

function channel(v: number): number {
  const c = v / 255
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
}

/** WCAG 2.x relative luminance of a `#rrggbb` colour. */
export function luminance(hex: string): number {
  const h = hex.replace('#', '')
  const r = channel(parseInt(h.slice(0, 2), 16))
  const g = channel(parseInt(h.slice(2, 4), 16))
  const b = channel(parseInt(h.slice(4, 6), 16))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

/** WCAG contrast ratio between two `#rrggbb` colours (1..21). */
export function contrastRatio(a: string, b: string): number {
  const la = luminance(a)
  const lb = luminance(b)
  const hi = Math.max(la, lb)
  const lo = Math.min(la, lb)
  return (hi + 0.05) / (lo + 0.05)
}

function token(map: Map<string, string>, name: string): string {
  const value = map.get(name)
  expect(value, `tokens.css does not declare ${name}`).toBeDefined()
  return value!
}

describe('text contrast (webui-visual-system: 文字对比度与标签语言)', () => {
  it('reads both themes out of the real tokens.css', () => {
    // Dark is the default palette; light re-maps the text ramp too.
    expect(token(dark, '--ak-text-faint')).not.toBe(token(light, '--ak-text-faint'))
    expect(dark.get('--ak-text-faint')).toMatch(/^#[0-9a-f]{6}$/)
    expect(light.get('--ak-text-faint')).toMatch(/^#[0-9a-f]{6}$/)
  })

  for (const [theme, map] of [
    ['dark', dark],
    ['light', light],
  ] as const) {
    it(`${theme}: every text token clears 4.5:1 on every surface`, () => {
      const failures: string[] = []
      for (const text of TEXT_TOKENS) {
        for (const surface of SURFACE_TOKENS) {
          const ratio = contrastRatio(token(map, text), token(map, surface))
          if (ratio < 4.5) {
            failures.push(
              `${theme} ${text} on ${surface} = ${ratio.toFixed(2)}:1 (needs 4.5)`,
            )
          }
        }
      }
      expect(failures).toEqual([])
    })
  }

  it('keeps the text ramp ordered, so a weaker level is never stronger', () => {
    for (const map of [dark, light]) {
      const surface = token(map, '--ak-surface')
      const ramp = TEXT_TOKENS.map((name) => contrastRatio(token(map, name), surface))
      // bright ≥ text ≥ dim ≥ faint, strictly descending overall.
      expect(ramp[0]).toBeGreaterThan(ramp[1]!)
      expect(ramp[1]).toBeGreaterThan(ramp[2]!)
      expect(ramp[2]).toBeGreaterThan(ramp[3]!)
    }
  })

  it('records the measured pairs (both themes, weakest surface)', () => {
    // The three surfaces named in the tasks.md record: bg, surface, surface-3
    // (the darkest/lightest extremes the text actually lands on).
    const measured: Record<string, number> = {}
    for (const [theme, map] of [
      ['dark', dark],
      ['light', light],
    ] as const) {
      for (const text of ['--ak-text-dim', '--ak-text-faint'] as const) {
        for (const surface of ['--ak-bg', '--ak-surface', '--ak-surface-3'] as const) {
          measured[`${theme} ${text} / ${surface}`] = Number(
            contrastRatio(token(map, text), token(map, surface)).toFixed(2),
          )
        }
      }
    }
    // Spot-check the values written into tasks.md 5.2 so the doc and the code
    // cannot silently disagree.
    expect(measured['dark --ak-text-dim / --ak-surface']).toBeCloseTo(6.76, 2)
    expect(measured['dark --ak-text-faint / --ak-surface-3']).toBeCloseTo(4.9, 1)
    expect(measured['light --ak-text-dim / --ak-surface']).toBeCloseTo(7.61, 2)
    expect(measured['light --ak-text-faint / --ak-surface-3']).toBeCloseTo(4.89, 2)
  })
})

describe('non-text contrast (webui-visual-system: 图标与控件的非文字对比度)', () => {
  for (const [theme, map] of [
    ['dark', dark],
    ['light', light],
  ] as const) {
    it(`${theme}: every icon/control foreground clears 3:1 on every surface`, () => {
      const failures: string[] = []
      for (const fg of ICON_FOREGROUNDS) {
        for (const surface of SURFACE_TOKENS) {
          const ratio = contrastRatio(token(map, fg), token(map, surface))
          if (ratio < 3) {
            failures.push(`${theme} ${fg} on ${surface} = ${ratio.toFixed(2)}:1 (needs 3)`)
          }
        }
      }
      expect(failures).toEqual([])
    })
  }

  it('records the weakest icon/control pairs, dim included (design D5)', () => {
    const measured: Record<string, number> = {}
    for (const [theme, map] of [
      ['dark', dark],
      ['light', light],
    ] as const) {
      for (const fg of ICON_FOREGROUNDS) {
        for (const surface of SURFACE_TOKENS) {
          measured[`${theme} ${fg} / ${surface}`] = Number(
            contrastRatio(token(map, fg), token(map, surface)).toFixed(2),
          )
        }
      }
    }
    // The row-tail ⋯ default: dim glyph on its surface-2 background.
    expect(measured['dark --ak-text-dim / --ak-surface-2']).toBeCloseTo(6.32, 2)
    expect(measured['light --ak-text-dim / --ak-surface-2']).toBeCloseTo(6.8, 1)
    // The dim weakened state never drops below the 3:1 non-text floor on any
    // surface — the point of moving weakening out of `opacity`.
    for (const theme of ['dark', 'light'] as const) {
      for (const surface of SURFACE_TOKENS) {
        expect(measured[`${theme} --ak-text-dim / ${surface}`]).toBeGreaterThanOrEqual(3)
      }
    }
    // Global weakest pair across the icon/control foreground set (spot-locked
    // so a re-tuned hex cannot silently cross the floor).
    const weakest = Math.min(...Object.values(measured))
    expect(weakest).toBeGreaterThanOrEqual(3)
    expect(measured['light --ak-accent / --ak-surface-3']).toBeCloseTo(5.12, 2)
  })
})

// -- webui-brand-info-popup 3.4: the brand version slot stays readable ------

/**
 * The brand version slot is the one sanctioned 11px step. Small type is only
 * acceptable on the dim-but-readable token, so both facts are locked here: a
 * future edit cannot shrink it onto a weaker colour or re-tune the colour
 * under the 4.5:1 floor in either theme.
 */
describe('brand version slot contrast (brand-info-popup 3.4)', () => {
  const shellSource = readFileSync(join(here, '..', 'app-shell.ts'), 'utf8')
  const versionBlock = shellSource.match(/\.version\s*\{([^}]*)\}/)?.[1] ?? ''

  it('takes the dim text token at the 2xs step, not an ad-hoc colour', () => {
    expect(versionBlock, 'app-shell.ts must declare .version').not.toBe('')
    expect(versionBlock).toMatch(/font-size:\s*var\(--ak-fs-2xs/)
    expect(versionBlock).toMatch(/color:\s*var\(--ak-text-dim\)/)
  })

  for (const [theme, map] of [
    ['dark', dark],
    ['light', light],
  ] as const) {
    it(`${theme}: the version text clears 4.5:1 on every surface`, () => {
      const failures: string[] = []
      for (const surface of SURFACE_TOKENS) {
        const ratio = contrastRatio(token(map, '--ak-text-dim'), token(map, surface))
        if (ratio < 4.5) {
          failures.push(`${theme} --ak-text-dim on ${surface} = ${ratio.toFixed(2)}:1 (needs 4.5)`)
        }
      }
      expect(failures).toEqual([])
    })
  }
})
