// @vitest-environment node
import { describe, expect, it } from 'vitest'
import {
  MIN_TEXT_CONTRAST,
  contrastRatio,
  parseAnsi,
  readableForeground,
  stripAnsi,
  type AnsiSegment,
} from './ansi.js'

/** Join a parse result back to its visible text (escapes for supported SGR). */
function visible(segments: AnsiSegment[]): string {
  return segments.map((s) => s.text).join('')
}

describe('parseAnsi — SGR (webui-ui: ANSI 序列渲染为着色文本)', () => {
  it('maps the basic 8/16 colours', () => {
    expect(parseAnsi('\u001b[32mgreen')).toEqual([{ text: 'green', fg: '#0dbc79', bg: undefined, bold: undefined }])
    expect(parseAnsi('\u001b[31mred')[0]!.fg).toBe('#cd3131')
    expect(parseAnsi('\u001b[37mwhite')[0]!.fg).toBe('#e5e5e5')
    // Bright range (90..97).
    expect(parseAnsi('\u001b[92mbright')[0]!.fg).toBe('#23d18b')
  })

  it('parses 256-colour foreground and background', () => {
    const segs = parseAnsi('\u001b[38;5;196mX\u001b[48;5;21mY')
    expect(segs[0]).toEqual({ text: 'X', fg: '#ff0000', bg: undefined, bold: undefined })
    expect(segs[1]).toEqual({ text: 'Y', fg: '#ff0000', bg: '#0000ff', bold: undefined })
    // A grayscale index (232..255).
    expect(parseAnsi('\u001b[38;5;232mG')[0]!.fg).toBe('#080808')
  })

  it('parses truecolor foreground and background', () => {
    expect(parseAnsi('\u001b[38;2;18;52;86mC')[0]!.fg).toBe('#123456')
    expect(parseAnsi('\u001b[48;2;255;128;0mC')[0]!.bg).toBe('#ff8000')
  })

  it('tracks bold and reset', () => {
    const segs = parseAnsi('\u001b[1;31mbold-red\u001b[0mplain')
    expect(segs).toHaveLength(2)
    expect(segs[0]).toEqual({ text: 'bold-red', fg: '#cd3131', bg: undefined, bold: true })
    expect(segs[1]).toEqual({ text: 'plain', fg: undefined, bg: undefined, bold: undefined })
    // SGR 22 clears bold but keeps the colour.
    const dim = parseAnsi('\u001b[1mbig\u001b[22msmall')
    expect(dim[0]!.bold).toBe(true)
    expect(dim[1]!.bold).toBeUndefined()
  })

  it('resets the foreground with 39 while keeping the text', () => {
    const segs = parseAnsi('\u001b[35mmagenta\u001b[39mnormal')
    expect(segs[0]!.fg).toBe('#bc3fbc')
    expect(segs[1]!.fg).toBeUndefined()
    expect(visible(segs)).toBe('magentanormal')
  })

  it('keeps an incomplete sequence as literal text', () => {
    // No final byte before end of line.
    expect(visible(parseAnsi('abc\u001b[3'))).toBe('abc\u001b[3')
    expect(visible(parseAnsi('\u001b['))).toBe('\u001b[')
    // A lone ESC is ordinary text.
    expect(visible(parseAnsi('x\u001b'))).toBe('x\u001b')
  })

  it('preserves non-SGR sequences verbatim without breaking the rest of the line', () => {
    // CSI K (erase line) is not SGR: kept as text, the green text still renders.
    const segs = parseAnsi('\u001b[32mok\u001b[0Kmore')
    expect(visible(segs)).toBe('ok\u001b[0Kmore')
    expect(segs[0]!.fg).toBe('#0dbc79')
    // OSC 0 title sequence (BEL terminated) is kept.
    const osc = parseAnsi('\u001b]0;title\u0007text')
    expect(visible(osc)).toBe('\u001b]0;title\u0007text')
    // An unterminated OSC keeps the rest.
    expect(visible(parseAnsi('a\u001b]8;;http://x'))).toBe('a\u001b]8;;http://x')
  })

  it('handles a very long line without dropping content', () => {
    const line = `${'\u001b[31m'}${'x'.repeat(100_000)}`
    const segs = parseAnsi(line)
    expect(visible(segs)).toBe('x'.repeat(100_000))
    expect(segs[0]!.fg).toBe('#cd3131')
  })

  it('caps the number of interpreted sequences on pathological input', () => {
    // More sequences than the cap: the tail is preserved as literal text
    // rather than interpreted, so nothing is lost.
    const sequence = '\u001b[31m'
    const line = sequence.repeat(2000) + 'tail'
    const segs = parseAnsi(line)
    expect(visible(segs).endsWith('tail')).toBe(true)
    expect(visible(segs)).toContain('\u001b[31m')
  })

  it('returns no segments for an empty line', () => {
    expect(parseAnsi('')).toEqual([])
  })
})

describe('stripAnsi — 复制为纯文本 (webui-ui: 复制结果 MUST 为纯文本)', () => {
  it('removes SGR and unsupported sequences but keeps the text', () => {
    expect(stripAnsi('\u001b[32mgreen\u001b[0m plain')).toBe('green plain')
    expect(stripAnsi('ok\u001b[0Kdone')).toBe('okdone')
    expect(stripAnsi('\u001b]0;title\u0007text')).toBe('text')
    expect(stripAnsi('a\u001b]8;;http://x\u001b\\b')).toBe('ab')
  })

  it('leaves no escape byte behind, even for truncated sequences', () => {
    for (const line of ['abc\u001b[3', '\u001b[', 'x\u001b', 'a\u001b]8;;open']) {
      const plain = stripAnsi(line)
      expect(plain).not.toContain('\u001b')
    }
    expect(stripAnsi('abc\u001b[3')).toBe('abc[3')
    expect(stripAnsi('x\u001b')).toBe('x')
  })

  it('keeps the text a malformed sequence would have hidden', () => {
    // An invalid final byte (\r, another control char, non-ASCII) ends the
    // parameter run: parseAnsi renders the rest, so the clipboard carries it.
    const lines = [
      '\u001b[32中文',
      '\u001b[3\rprogress 50%',
      '\u001b]0;title tail text',
      'a\u001b(Bb',
    ]
    expect(stripAnsi(lines[0]!)).toBe('[32中文')
    expect(stripAnsi(lines[1]!)).toBe('[3\rprogress 50%')
    expect(stripAnsi(lines[2]!)).toBe(']0;title tail text')
    expect(stripAnsi(lines[3]!)).toBe('a(Bb')
    for (const line of lines) expect(stripAnsi(line)).not.toContain('\u001b')
  })
})

describe('readableForeground — 对比度兜底 (webui-ui: ANSI 前景色 MUST 保持可读)', () => {
  // Palette values mirror log-viewer's component-local --log-* variables.
  const black = { fg: '#e6e9ef', bg: '#0f1115' }
  const white = { fg: '#1f2328', bg: '#ffffff' }
  const cream = { fg: '#4a4234', bg: '#f2eddf' }

  it('keeps a readable foreground unchanged', () => {
    expect(readableForeground('#0dbc79', black.bg, black.fg)).toBe('#0dbc79')
    expect(readableForeground('#cd3131', white.bg, white.fg)).toBe('#cd3131')
  })

  it('falls back to the palette text colour on paper white and cream', () => {
    // Bright yellow is invisible on a light surface (paper / cream档).
    for (const palette of [white, cream]) {
      const fallback = readableForeground('#f5f543', palette.bg, palette.fg)
      expect(fallback).toBe(palette.fg)
      expect(contrastRatio('#f5f543', palette.bg)).toBeLessThan(MIN_TEXT_CONTRAST)
    }
  })

  it('inherits (undefined) when no explicit foreground is set', () => {
    expect(readableForeground(undefined, cream.bg, cream.fg)).toBeUndefined()
  })
})
