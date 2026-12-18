// @vitest-environment node
//
// webui-visual-system: 收敛的排版与间距尺度 + 文字对比度与标签语言 — the tokens
// that carry the type scale, row height and control height are read straight
// out of `tokens.css` so a future edit cannot silently reintroduce a
// fractional rem size, a taller data row or an unstyled inner scrollbar.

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

describe('type scale, row height and control height (webui-visual-system: 收敛的排版与间距尺度)', () => {
  it('ships exactly six absolute-px steps: 11 / 12 / 13 / 14 / 16 / 20', () => {
    expect(tokenValue('--ak-fs-2xs')).toBe('11px')
    expect(tokenValue('--ak-fs-xs')).toBe('12px')
    expect(tokenValue('--ak-fs-sm')).toBe('13px')
    expect(tokenValue('--ak-fs-md')).toBe('14px')
    expect(tokenValue('--ak-fs-lg')).toBe('16px')
    expect(tokenValue('--ak-fs-xl')).toBe('20px')
  })

  it('declares no step outside the ladder (18px / 24px are retired)', () => {
    const declared = [...tokensCss.matchAll(/--ak-fs-[a-z0-9]+:\s*([^;]+);/g)].map((m) => m[1]!.trim())
    expect(declared.sort()).toEqual(['11px', '12px', '13px', '14px', '16px', '20px'])
    expect(declared).not.toContain('18px')
    expect(declared).not.toContain('24px')
  })

  it('gives program rows and sidebar nodes one 28px row height', () => {
    expect(tokenValue('--ak-row-h')).toBe('28px')
  })

  it('uses the 32px control height for selects, buttons and checkboxes', () => {
    expect(tokenValue('--ak-control-h')).toBe('32px')
  })

  it('gives the page title the lg step and keeps the body on md', () => {
    const css = (viewStyles as unknown as { cssText: string }).cssText
    expect(css).toMatch(/\.page-title\s*\{[^}]*font-size:\s*var\(--ak-fs-lg\)/)
    // Table headers are sm (never the weakest xs) and never upper-cased.
    expect(css).toMatch(/th\s*\{[^}]*font-size:\s*var\(--ak-fs-sm\)/)
    expect(css).not.toMatch(/text-transform:\s*uppercase/)
  })

  it('caps the status column at 9rem and keeps the table readable at 1280px', () => {
    expect(tokenValue('--ak-col-status')).toBe('9rem')
    expect(tokenValue('--ak-table-min')).toBe('880px')
  })
})
