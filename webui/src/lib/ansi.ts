/**
 * SGR (ANSI colour) parsing for the log viewer (webui-ui: 日志查看 — ANSI 序列渲染为着色文本).
 *
 * `parseAnsi(line)` is a pure function that turns one log line into styled
 * segments. Only SGR sequences (`CSI … m`) are interpreted; every other
 * control sequence — non-SGR CSI, OSC, an incomplete sequence at end of line,
 * or anything past the sequence cap on a pathological line — is preserved
 * verbatim as text (webui-ui: 不支持的序列原样保留). The caller renders the
 * segments as text nodes with inline styles, never as HTML (design D2).
 */

export interface AnsiSegment {
  text: string
  /** Foreground `#rrggbb`. `undefined` means "inherit the row colour". */
  fg?: string
  /** Background `#rrggbb`. `undefined` means "no explicit background". */
  bg?: string
  bold?: boolean
}

/** The 16 base colours (xterm defaults, VS Code tuned for readability). */
const BASE_16 = [
  '#000000', // 0 black
  '#cd3131', // 1 red
  '#0dbc79', // 2 green
  '#e5e510', // 3 yellow
  '#2472c8', // 4 blue
  '#bc3fbc', // 5 magenta
  '#11a8cd', // 6 cyan
  '#e5e5e5', // 7 white
  '#666666', // 8 bright black
  '#f14c4c', // 9 bright red
  '#23d18b', // 10 bright green
  '#f5f543', // 11 bright yellow
  '#3b8eea', // 12 bright blue
  '#d670d6', // 13 bright magenta
  '#29b8db', // 14 bright cyan
  '#ffffff', // 15 bright white
] as const

/** Stop interpreting after this many SGR sequences (guards pathological lines). */
const MAX_SEQUENCES = 1024

/** WCAG AA normal-text floor used by the contrast fallback. */
export const MIN_TEXT_CONTRAST = 4.5

const ESC = '\u001b'

interface Style {
  fg?: string
  bg?: string
  bold?: boolean
}

function hex(r: number, g: number, b: number): string {
  const part = (v: number) =>
    Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')
  return `#${part(r)}${part(g)}${part(b)}`
}

/** xterm 256-colour palette index → `#rrggbb`. */
function colour256(n: number): string {
  if (n < 16) return BASE_16[n]!
  if (n < 232) {
    const c = n - 16
    const step = (v: number) => (v === 0 ? 0 : 55 + v * 40)
    return hex(step(Math.floor(c / 36)), step(Math.floor((c % 36) / 6)), step(c % 6))
  }
  const v = 8 + (n - 232) * 10
  return hex(v, v, v)
}

function sameStyle(a: AnsiSegment, s: Style): boolean {
  return a.fg === s.fg && a.bg === s.bg && (a.bold ?? false) === (s.bold ?? false)
}

function pushText(out: AnsiSegment[], text: string, style: Style): void {
  if (text === '') return
  const last = out[out.length - 1]
  if (last && sameStyle(last, style)) {
    last.text += text
    return
  }
  out.push({ text, fg: style.fg, bg: style.bg, bold: style.bold })
}

/**
 * Parse `CSI 38/48 ; 5 ; n` (256) or `CSI 38/48 ; 2 ; r ; g ; b` (truecolor).
 * Returns the colour and the index after its last parameter, or `null` when the
 * parameters are malformed (the whole sequence is then left as text upstream).
 */
function readExtended(
  parts: string[],
  k: number,
): { colour: string; next: number } | null {
  const mode = parts[k + 1]
  if (mode === '5') {
    const n = Number(parts[k + 2])
    if (!Number.isInteger(n) || n < 0 || n > 255) return null
    return { colour: colour256(n), next: k + 3 }
  }
  if (mode === '2') {
    const r = Number(parts[k + 2])
    const g = Number(parts[k + 3])
    const b = Number(parts[k + 4])
    if (![r, g, b].every((v) => Number.isInteger(v) && v >= 0 && v <= 255)) return null
    return { colour: hex(r, g, b), next: k + 5 }
  }
  return null
}

function applySgr(style: Style, params: string): void {
  const parts = params === '' ? ['0'] : params.split(';')
  for (let k = 0; k < parts.length; k++) {
    const raw = parts[k]!
    const n = raw === '' ? 0 : Number(raw)
    if (!Number.isInteger(n)) continue
    if (n === 0) {
      style.fg = undefined
      style.bg = undefined
      style.bold = undefined
    } else if (n === 1) {
      style.bold = true
    } else if (n === 22) {
      style.bold = undefined
    } else if (n >= 30 && n <= 37) {
      style.fg = BASE_16[n - 30]
    } else if (n === 39) {
      style.fg = undefined
    } else if (n >= 40 && n <= 47) {
      style.bg = BASE_16[n - 40]
    } else if (n === 49) {
      style.bg = undefined
    } else if (n >= 90 && n <= 97) {
      style.fg = BASE_16[n - 90 + 8]
    } else if (n >= 100 && n <= 107) {
      style.bg = BASE_16[n - 100 + 8]
    } else if (n === 38 || n === 48) {
      const ext = readExtended(parts, k)
      if (ext) {
        if (n === 38) style.fg = ext.colour
        else style.bg = ext.colour
        k = ext.next - 1
      }
    }
  }
}

/**
 * Split one log line into styled segments. Escapes never appear in the output
 * text unless the sequence was unsupported / incomplete, in which case the raw
 * bytes are kept so nothing is silently lost.
 */
export function parseAnsi(line: string): AnsiSegment[] {
  const out: AnsiSegment[] = []
  const style: Style = {}
  let buf = ''
  let sequences = 0
  let i = 0

  const flush = () => {
    pushText(out, buf, style)
    buf = ''
  }

  while (i < line.length) {
    const ch = line[i]!
    if (ch !== ESC) {
      buf += ch
      i++
      continue
    }
    const next = line[i + 1]
    if (next === undefined) {
      buf += ch
      i++
      continue
    }

    if (next === '[') {
      // CSI: parameter/intermediate bytes 0x20..0x3f, then one final 0x40..0x7e.
      const start = i
      let j = i + 2
      while (j < line.length) {
        const code = line.charCodeAt(j)
        if (code < 0x20 || code > 0x3f) break
        j++
      }
      if (j >= line.length) {
        // Incomplete sequence: keep it visible.
        buf += line.slice(start)
        break
      }
      const final = line.charCodeAt(j)
      if (final >= 0x40 && final <= 0x7e) {
        if (sequences >= MAX_SEQUENCES) {
          buf += line.slice(start)
          break
        }
        if (line[j] === 'm') {
          sequences++
          flush()
          applySgr(style, line.slice(i + 2, j))
        } else {
          buf += line.slice(start, j + 1)
        }
        i = j + 1
        continue
      }
      // Not a valid final byte: treat the ESC as ordinary text and continue.
      buf += ch
      i++
      continue
    }

    if (next === ']') {
      // OSC: BEL or ST terminated.
      const start = i
      let j = i + 2
      let end = -1
      while (j < line.length) {
        if (line[j] === '\u0007') {
          end = j + 1
          break
        }
        if (line[j] === ESC && line[j + 1] === '\\') {
          end = j + 2
          break
        }
        j++
      }
      if (end === -1) {
        buf += line.slice(start)
        break
      }
      buf += line.slice(start, end)
      i = end
      continue
    }

    // Any other ESC pair is preserved verbatim.
    buf += ch + next
    i += 2
  }

  flush()
  return out
}

/**
 * Drop every ANSI escape sequence from one line — the clipboard half of
 * design D4 ("复制结果 MUST 为纯文本"). Complete sequences are removed; a
 * malformed or truncated one keeps the characters [`parseAnsi`] renders and
 * loses only its ESC byte, so no ESC survives and no visible text is lost.
 */
export function stripAnsi(line: string): string {
  let out = ''
  let i = 0
  while (i < line.length) {
    const ch = line[i]!
    if (ch !== ESC) {
      out += ch
      i++
      continue
    }
    const next = line[i + 1]
    if (next === '[') {
      // CSI: parameter/intermediate bytes 0x20..0x3f, then one final 0x40..0x7e.
      let j = i + 2
      while (j < line.length) {
        const code = line.charCodeAt(j)
        if (code < 0x20 || code > 0x3f) break
        j++
      }
      if (j < line.length) {
        const final = line.charCodeAt(j)
        if (final >= 0x40 && final <= 0x7e) {
          i = j + 1
          continue
        }
      }
      // Malformed or truncated: `parseAnsi` shows these characters, so keep
      // them and drop only the ESC byte.
      out += line.slice(i + 1, j)
      i = j
      continue
    }
    if (next === ']') {
      // OSC: BEL or ST terminated. An unterminated one keeps its text.
      let j = i + 2
      let end = -1
      while (j < line.length) {
        if (line[j] === '\u0007') {
          end = j + 1
          break
        }
        if (line[j] === ESC && line[j + 1] === '\\') {
          end = j + 2
          break
        }
        j++
      }
      if (end !== -1) {
        i = end
        continue
      }
      out += line.slice(i + 1)
      i = line.length
      continue
    }
    // Any other ESC pair: drop the ESC, keep the character it precedes.
    if (next === undefined) {
      i += 1
      continue
    }
    out += next
    i += 2
  }
  return out
}

/** WCAG 2.x relative luminance of a `#rrggbb` colour. */
export function luminance(colour: string): number {
  const h = colour.replace('#', '')
  const channel = (v: number) => {
    const c = v / 255
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
  }
  return (
    0.2126 * channel(parseInt(h.slice(0, 2), 16)) +
    0.7152 * channel(parseInt(h.slice(2, 4), 16)) +
    0.0722 * channel(parseInt(h.slice(4, 6), 16))
  )
}

/** WCAG contrast ratio between two `#rrggbb` colours (1..21). */
export function contrastRatio(a: string, b: string): number {
  const la = luminance(a)
  const lb = luminance(b)
  const hi = Math.max(la, lb)
  const lo = Math.min(la, lb)
  return (hi + 0.05) / (lo + 0.05)
}

/**
 * Contrast fallback (design D2 / webui-ui: ANSI 前景色在所选配色档位下 MUST
 * 保持可读). When an explicit foreground sits below the WCAG AA body-text floor
 * against the effective background, fall back to the palette's own text colour;
 * the non-colour attributes (bold) are applied separately and survive.
 */
export function readableForeground(
  fg: string | undefined,
  bg: string,
  fallback: string,
): string | undefined {
  if (fg === undefined) return undefined
  return contrastRatio(fg, bg) < MIN_TEXT_CONTRAST ? fallback : fg
}
