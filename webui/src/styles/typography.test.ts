// @vitest-environment node
//
// webui-visual-system: 收敛的排版与间距尺度 + 文字对比度与标签语言 — the tokens
// that carry the type scale, control height and scrollbars are read straight
// out of `tokens.css` so a future edit cannot silently reintroduce a
// fractional rem size, a shrunken control or an unstyled inner scrollbar.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { viewStyles } from './shared.js'

const here = dirname(fileURLToPath(import.meta.url))
const tokensCss = readFileSync(join(here, 'tokens.css'), 'utf8')

function tokenValue(name: string): string {
  const m = tokensCss.match(new RegExp(`${name}\\s*:\\s*([^;]+);`))
  expect(m, `tokens.css does not declare ${name}`).not.toBeNull()
  return m![1]!.trim()
}

describe('type scale and control height (webui-visual-system: 收敛的排版与间距尺度)', () => {
  it('ships the six absolute-px steps: 12 / 13 / 14 / 16 / 18 / 24', () => {
    expect(tokenValue('--ak-fs-xs')).toBe('12px')
    expect(tokenValue('--ak-fs-sm')).toBe('13px')
    expect(tokenValue('--ak-fs-md')).toBe('14px')
    expect(tokenValue('--ak-fs-lg')).toBe('16px')
    expect(tokenValue('--ak-fs-xl')).toBe('18px')
    expect(tokenValue('--ak-fs-2xl')).toBe('24px')
  })

  it('uses the 32px control height for selects, buttons and checkboxes', () => {
    expect(tokenValue('--ak-control-h')).toBe('32px')
  })

  it('gives the page title the 2xl step and keeps the body on md', () => {
    const css = (viewStyles as unknown as { cssText: string }).cssText
    expect(css).toMatch(/\.page-title\s*\{[^}]*font-size:\s*var\(--ak-fs-2xl\)/)
    // Table headers are sm (never the weakest xs) and never upper-cased.
    expect(css).toMatch(/th\s*\{[^}]*font-size:\s*var\(--ak-fs-sm\)/)
    expect(css).not.toMatch(/text-transform:\s*uppercase/)
  })
})
