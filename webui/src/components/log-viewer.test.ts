// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { encode } from '@msgpack/msgpack'
import './log-viewer.js'
import type { AkLogViewer } from './log-viewer.js'
import { ConsoleStore } from '../lib/store.js'
import { MSG, type StreamId } from '../lib/types.js'
import { setThemeMode } from '../theme.js'

class FakeWebSocket {
  static OPEN = 1
  static CONNECTING = 0
  static CLOSED = 3
  static instances: FakeWebSocket[] = []
  readyState = FakeWebSocket.CONNECTING
  sent: Uint8Array[] = []
  onopen: (() => void) | null = null
  onclose: (() => void) | null = null
  onerror: (() => void) | null = null
  onmessage: ((ev: { data: ArrayBuffer }) => void) | null = null

  constructor(public url: string) {
    FakeWebSocket.instances.push(this)
  }
  send(data: unknown): void {
    this.sent.push(data as Uint8Array)
  }
  close(): void {
    this.readyState = FakeWebSocket.CLOSED
    this.onclose?.()
  }
  serverOpen(): void {
    this.readyState = FakeWebSocket.OPEN
    this.onopen?.()
  }
  serverFrame(frame: Uint8Array): void {
    this.onmessage?.({ data: new Uint8Array(frame).buffer })
  }
}

function logFrame(program: string, stream: StreamId, text: string): Uint8Array {
  const name = new TextEncoder().encode(program)
  const body = new TextEncoder().encode(text)
  const out = new Uint8Array(1 + 2 + name.length + 1 + body.length)
  let i = 0
  out[i++] = MSG.LOG
  out[i++] = name.length >> 8
  out[i++] = name.length & 0xff
  out.set(name, i)
  i += name.length
  out[i++] = stream
  out.set(body, i)
  return out
}

function gapFrame(program: string, stream: StreamId, skipped: number): Uint8Array {
  const name = new TextEncoder().encode(program)
  const out = new Uint8Array(1 + 2 + name.length + 1 + 8)
  let i = 0
  out[i++] = MSG.LOG_GAP
  out[i++] = name.length >> 8
  out[i++] = name.length & 0xff
  out.set(name, i)
  i += name.length
  out[i++] = stream
  new DataView(out.buffer).setBigUint64(i, BigInt(skipped))
  return out
}

/** Minimal snapshot: the daemon and program log-buffer projections. */
function snapshotFrame(
  opts: { daemonBytes?: number; programs?: Record<string, number> } = {},
): Uint8Array {
  const daemon: Record<string, unknown> = {}
  if (opts.daemonBytes !== undefined) daemon.log_buffer_bytes = opts.daemonBytes
  const programs = Object.entries(opts.programs ?? {}).map(([name, bytes]) => ({
    name,
    log_buffer_bytes: bytes,
  }))
  const payload = encode({
    daemon,
    programs,
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
  })
  const out = new Uint8Array(payload.length + 1)
  out[0] = MSG.SNAPSHOT
  out.set(payload, 1)
  return out
}

describe('ak-log-viewer', () => {
  let store: ConsoleStore
  let ws: FakeWebSocket
  let el: AkLogViewer

  beforeEach(async () => {
    localStorage.clear()
    vi.useFakeTimers()
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    // The store probes `GET /api/mode` at start; this viewer test has no
    // backend, so answer it offline (probe failure resolves to `daemon`).
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    store = new ConsoleStore()
    store.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    el = document.createElement('ak-log-viewer') as AkLogViewer
    el.store = store
    el.program = 'p'
    document.body.appendChild(el)
    await vi.advanceTimersByTimeAsync(10)
    expect(el.shadowRoot).not.toBeNull()
  })

  afterEach(() => {
    store.stop()
    el.remove()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    // Clipboard / object-URL shims installed by the copy & download tests.
    delete (navigator as unknown as { clipboard?: unknown }).clipboard
    delete (URL as unknown as { createObjectURL?: unknown }).createObjectURL
    delete (URL as unknown as { revokeObjectURL?: unknown }).revokeObjectURL
  })

  function rows(): (Element | null | undefined)[] {
    return [...el.shadowRoot!.querySelectorAll('.row, .gap-row')]
  }

  it('subscribes on attach and renders incoming lines', async () => {
    expect(JSON.parse(new TextDecoder().decode(ws.sent.at(-1)!))).toEqual({
      action: 'subscribe',
      program: 'p',
      stream: 'out',
    })
    ws.serverFrame(logFrame('p', 0, 'line-1\nline-2\n'))
    await vi.advanceTimersByTimeAsync(120)
    expect(rows().map((r) => r!.textContent)).toEqual(['line-1', 'line-2'])
  })

  it('renders gap markers with distinct styling, never as log lines', async () => {
    ws.serverFrame(gapFrame('p', 0, 250))
    ws.serverFrame(logFrame('p', 0, 'after\n'))
    await vi.advanceTimersByTimeAsync(120)
    const gap = el.shadowRoot!.querySelector('.gap-row')
    expect(gap).not.toBeNull()
    expect(gap!.textContent).toContain('250')
    expect(el.shadowRoot!.textContent).toContain('after')
  })

  it('stays bounded under a flood (MAX_ENTRIES)', async () => {
    for (let b = 0; b < 12; b++) {
      const lines = Array.from({ length: 500 }, (_, i) => `b${b}l${i}`).join('\n')
      ws.serverFrame(logFrame('p', 0, `${lines}\n`))
    }
    // 6000 lines pushed; render is rAF/throttle-batched.
    await vi.advanceTimersByTimeAsync(2000)
    expect(el.entryCount).toBeLessThanOrEqual(5000)
    expect(rows().length).toBeLessThanOrEqual(5000)
    // The OLDEST content is gone: b0l0 must not survive a 6000-line flood.
    const texts = rows().map((r) => r!.textContent)
    expect(texts).not.toContain('b0l0')
    expect(texts.at(-1)).toBe('b11l499')
  })

  it('switching to stderr unsubscribes stdout and re-subscribes', async () => {
    const before = ws.sent.length
    const tabs = el.shadowRoot!.querySelector('ak-segmented') as unknown as {
      shadowRoot: ShadowRoot
    }
    tabs.shadowRoot.querySelectorAll<HTMLButtonElement>('button')[1]!.click()
    await vi.advanceTimersByTimeAsync(10)
    expect(JSON.parse(new TextDecoder().decode(ws.sent.at(-2)!))).toEqual({
      action: 'unsubscribe',
      program: 'p',
      stream: 'out',
    })
    expect(JSON.parse(new TextDecoder().decode(ws.sent.at(-1)!))).toEqual({
      action: 'subscribe',
      program: 'p',
      stream: 'err',
    })
    expect(before).toBeGreaterThan(0)
  })

  it('follow pins to bottom; manual scroll-up suspends following', async () => {
    ws.serverFrame(logFrame('p', 0, Array.from({ length: 200 }, (_, i) => `l${i}`).join('\n') + '\n'))
    await vi.advanceTimersByTimeAsync(150)
    const scroller = el.shadowRoot!.querySelector('.scroller') as HTMLElement
    // happy-dom has no real layout: scrollHeight is 0, so "at bottom" holds
    // and the follow checkbox stays on after paint.
    expect(el.following).toBe(true)
    // Simulate the user scrolling up (viewport not at bottom).
    Object.defineProperty(scroller, 'scrollHeight', { value: 5000, configurable: true })
    Object.defineProperty(scroller, 'clientHeight', { value: 200, configurable: true })
    scroller.scrollTop = 100
    scroller.dispatchEvent(new Event('scroll'))
    expect(el.following).toBe(false)
    // Return to bottom → following resumes.
    scroller.scrollTop = 4800
    scroller.dispatchEvent(new Event('scroll'))
    expect(el.following).toBe(true)
  })

  it('defaults to the terminal-black palette (webui-ui: 缺省黑底白字)', async () => {
    expect(el.palette).toBe('black')
    expect(el.getAttribute('data-log-palette')).toBe('black')
    const select = el.shadowRoot!.querySelector('ak-select.palette-select') as unknown as HTMLElement & { value: string }
    expect(select.value).toBe('black')
  })

  it('switches palettes immediately and persists the choice (webui-ui: 档位切换即时生效且持久)', async () => {
    const select = el.shadowRoot!.querySelector('ak-select.palette-select') as unknown as HTMLElement & { value: string }
    select.value = 'cream'
    select.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    await el.updateComplete
    // Immediate effect: the host attribute that drives the variable groups.
    expect(el.getAttribute('data-log-palette')).toBe('cream')
    expect(localStorage.getItem('ak.log_style')).toBe('cream')
    el.remove()

    // A fresh viewer (page reload equivalent) comes back on the chosen档.
    const el2 = document.createElement('ak-log-viewer') as AkLogViewer
    el2.store = store
    el2.program = 'p'
    document.body.appendChild(el2)
    await el2.updateComplete
    expect(el2.palette).toBe('cream')
    expect(el2.getAttribute('data-log-palette')).toBe('cream')
    el2.remove()
  })

  it('renders no waiting placeholder for an empty program (webui-ui: 空输出无占位文案)', async () => {
    // No frames sent: the program has produced no output yet.
    await vi.advanceTimersByTimeAsync(120)
    const root = el.shadowRoot!
    expect(root.textContent).not.toContain('等待输出')
    expect(root.querySelector('.empty-hint')).toBeNull()
    // The row counter is unaffected.
    expect(root.querySelector('.meta')?.textContent).toContain('0 行')
  })

  it('keeps the palette fixed when the app theme flips to wa-dark (webui-visual-system: 不随应用主题翻转)', async () => {
    // Component-level equivalent: the compiled stylesheet must bind every log
    // colour to the palette-local variables (never theme tokens), and the
    // three spec'd palettes must all be present.
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    expect(css).toContain(':host([data-log-palette=\'white\'])')
    expect(css).toContain(':host([data-log-palette=\'cream\'])')
    // Spec-locked cream values (webui-visual-system: 米黄档).
    expect(css).toContain('#f2eddf')
    expect(css).toContain('#4a4234')
    // The scroller colours come from the locals only — no theme token can
    // reach the log area, so a `wa-dark` flip cannot re-skin it.
    expect(css).toMatch(/\.row\s*\{[^}]*var\(--log-fg\)/)
    expect(css).toMatch(/\.row\[data-stream='1'\]\s*\{[^}]*var\(--log-err\)/)
    expect(css).toMatch(/\.gap-row\s*\{[^}]*var\(--log-gap\)/)
    expect(css).not.toContain('--ak-well')
    expect(css).not.toContain('--ak-status-failed')
    expect(css).not.toContain('--ak-signal')
    // And the runtime attribute that keys the groups is theme-independent.
    document.documentElement.classList.add('wa-dark')
    expect(el.getAttribute('data-log-palette')).toBe('black')
    document.documentElement.classList.remove('wa-dark')
  })

  // -- webui-navigation-density-and-theme 4.2 ------------------------------
  it('keeps the log palette fixed when the console theme mode changes (4.2)', async () => {
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // Every log colour comes from component-local palette variables, so no
    // theme token can re-skin the log area.
    expect(css).not.toContain('--ak-well')
    expect(css).not.toContain('--ak-status')
    expect(css).not.toContain('--ak-signal')

    // Switching the console theme to light then dark never touches the palette.
    setThemeMode('light')
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)
    await el.updateComplete
    expect(el.getAttribute('data-log-palette')).toBe('black')

    setThemeMode('dark')
    expect(document.documentElement.classList.contains('wa-dark')).toBe(true)
    await el.updateComplete
    expect(el.getAttribute('data-log-palette')).toBe('black')
  })

  // -- refine-webui-visual-actions 5.4: 控件同源 -----------------------------

  it('delegates the follow checkbox to the console control (no platform default)', () => {
    const follow = el.shadowRoot!.querySelector('ak-checkbox.follow') as unknown as {
      shadowRoot: ShadowRoot
      checked: boolean
    }
    expect(follow).not.toBeNull()
    // The control owns the pixels; the log viewer only supplies state
    // (webui-visual-system: 控件外观统一).
    expect(follow.checked).toBe(el.following)
    expect(follow.shadowRoot.querySelector('input[type="checkbox"]')).not.toBeNull()
  })

  it('uses the console controls for the stream tabs and the palette drop-down', () => {
    const tabs = el.shadowRoot!.querySelector('ak-segmented.tabs') as unknown as {
      shadowRoot: ShadowRoot
    }
    const palette = el.shadowRoot!.querySelector('ak-select.palette-select')!
    expect(tabs).not.toBeNull()
    expect(palette).not.toBeNull()
    expect(
      tabs.shadowRoot.querySelectorAll('[role="radio"]').length,
    ).toBe(2)
  })

  it('wraps the toolbar instead of compressing its labels', () => {
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // A control label is never squeezed to its first character or broken
    // across lines: the row folds instead
    // (webui-visual-system: 工具条控件完整显示).
    expect(css).toMatch(/\.toolbar\s*\{[^}]*flex-wrap:\s*wrap/)
    expect(css).toMatch(/\.toolbar > \*\s*\{[^}]*flex:\s*0 0 auto/)
    expect(css).toMatch(/\.toolbar > \*\s*\{[^}]*white-space:\s*nowrap/)
  })

  it('gives the inner log scroller the page scrollbar styling', () => {
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // Shadow roots do not inherit the document's scrollbar rules: the kit's
    // shared fragment must be part of this component's own styles.
    expect(css).toMatch(/scrollbar-width:\s*thin/)
    expect(css).toMatch(/scrollbar-color:\s*var\(--ak-border-strong\)/)
    expect(css).toMatch(/::-webkit-scrollbar-thumb/)
  })

  // -- fix-webui-detail-and-bar-layout 3.1/3.2 -----------------------------

  it('manual refresh re-fetches the tail while paused and re-anchors by ratio (webui-ui: 暂停跟随时手动刷新)', async () => {
    // Simulate real layout: each painted row is 24px and the viewport is
    // 200px, so scrollHeight tracks the painted rows and scrollTop clamps to 0
    // when they are cleared. happy-dom does neither on its own — the getters
    // stand in for the browser's geometry so the assertion reflects the
    // clamping semantics instead of an absolute offset jsdom would keep.
    const ROW = 24
    const scroller = el.shadowRoot!.querySelector('.scroller') as HTMLElement
    Object.defineProperty(scroller, 'scrollHeight', {
      configurable: true,
      get: () => scroller.querySelectorAll('.row, .gap-row').length * ROW,
    })
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, get: () => 200 })

    const oldLines = Array.from({ length: 250 }, (_, i) => `old-${i}`).join('\n')
    ws.serverFrame(logFrame('p', 0, `${oldLines}\n`))
    await vi.advanceTimersByTimeAsync(120)
    expect(scroller.scrollHeight).toBe(250 * ROW)

    // Pause following mid-history (not at the bottom).
    scroller.scrollTop = 1000
    scroller.dispatchEvent(new Event('scroll'))
    expect(el.following).toBe(false)
    const savedRatio = scroller.scrollTop / (scroller.scrollHeight - scroller.clientHeight)

    const before = ws.sent.length
    el.shadowRoot!.querySelector<HTMLButtonElement>('button.refresh')!.click()
    await vi.advanceTimersByTimeAsync(10)
    // Exactly one refresh cycle: drop the stale view, then re-subscribe (the
    // server replays the stream's current tail on a fresh subscribe).
    expect(ws.sent.length).toBe(before + 2)
    expect(JSON.parse(new TextDecoder().decode(ws.sent.at(-2)!))).toEqual({
      action: 'unsubscribe',
      program: 'p',
      stream: 'out',
    })
    expect(JSON.parse(new TextDecoder().decode(ws.sent.at(-1)!))).toEqual({
      action: 'subscribe',
      program: 'p',
      stream: 'out',
    })

    // The replayed tail replaces the stale snapshot (no duplicate rows). It is
    // taller than the old view, so an absolute restore would land elsewhere.
    const tail = Array.from({ length: 300 }, (_, i) => `fresh-${i}`).join('\n')
    ws.serverFrame(logFrame('p', 0, `${tail}\n`))
    await vi.advanceTimersByTimeAsync(120)
    expect(rows()).toHaveLength(300)
    expect(rows()[0]!.textContent).toBe('fresh-0')
    expect(rows().at(-1)!.textContent).toBe('fresh-299')

    // The position is re-anchored by the SAME fraction of the new scrollable
    // range; the old absolute offset (clamped to 0 on clear) is not restored.
    const newRange = scroller.scrollHeight - scroller.clientHeight
    expect(scroller.scrollTop).toBe(Math.round(savedRatio * newRange))
    expect(scroller.scrollTop / newRange).toBeCloseTo(savedRatio, 4)
    // Following stays off.
    expect(el.following).toBe(false)
  })

  it('produces no request when following is on (webui-ui: 暂停跟随时手动刷新)', async () => {
    expect(el.following).toBe(true)
    const before = ws.sent.length
    el.shadowRoot!.querySelector<HTMLButtonElement>('button.refresh')!.click()
    await vi.advanceTimersByTimeAsync(10)
    expect(ws.sent.length).toBe(before)
  })

  // -- webui-resilience-and-log-reading 3.2 / 3.3 / 3.4 --------------------

  async function selectPalette(style: 'black' | 'white' | 'cream'): Promise<void> {
    const select = el.shadowRoot!.querySelector('ak-select.palette-select') as unknown as HTMLElement & { value: string }
    select.value = style
    select.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    await el.updateComplete
  }

  it('renders SGR colours through controlled DOM with no visible escapes (3.2)', async () => {
    ws.serverFrame(logFrame('p', 0, '\u001b[32mgreen text\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    const row = el.shadowRoot!.querySelector('.row')!
    // The escape is consumed: only the visible text reaches the row.
    expect(row.textContent).toBe('green text')
    expect(row.textContent).not.toContain('\u001b')
    expect(row.textContent).not.toContain('^[')
    const span = row.querySelector('span')!
    expect(span.style.color).toBe('#0dbc79')
    expect(span.children).toHaveLength(0)
  })

  it('keeps log text inert — a <script> line creates no element (3.2)', async () => {
    ws.serverFrame(logFrame('p', 0, '\u001b[31m<script>alert(1)</script>\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    const row = el.shadowRoot!.querySelector('.row')!
    expect(row.textContent).toBe('<script>alert(1)</script>')
    expect(row.querySelector('script')).toBeNull()
    // Only the styled span was created; no markup nodes from the payload.
    expect(row.querySelectorAll('*')).toHaveLength(1)
  })

  it('preserves unsupported sequences as text without breaking the line (3.2)', async () => {
    ws.serverFrame(logFrame('p', 0, '\u001b[32mok\u001b[0Kdone\n'))
    await vi.advanceTimersByTimeAsync(120)
    const row = el.shadowRoot!.querySelector('.row')!
    // The non-SGR CSI stays visible; the coloured run still renders green.
    expect(row.textContent).toBe('ok\u001b[0Kdone')
    expect(row.querySelector('span')!.style.color).toBe('#0dbc79')
  })

  it('falls back low-contrast foregrounds to the palette text colour, keeping bold (3.3)', async () => {
    await selectPalette('cream')
    ws.serverFrame(logFrame('p', 0, '\u001b[1;93mCAUTION\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    const span = el.shadowRoot!.querySelector('.row span') as HTMLElement
    // Bright yellow is unreadable on cream: replaced by the cream body colour.
    expect(span.style.color).toBe('#4a4234')
    expect(span.style.fontWeight).toBe('700')

    await selectPalette('white')
    el.shadowRoot!.querySelectorAll('.row, .gap-row').forEach((n) => n.remove())
    ws.serverFrame(logFrame('p', 0, '\u001b[93mCAUTION\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    const whiteSpan = el.shadowRoot!.querySelector('.row span') as HTMLElement
    expect(whiteSpan.style.color).toBe('#1f2328')
  })

  it('keeps a high-contrast ANSI colour on the terminal-black palette (3.3)', async () => {
    ws.serverFrame(logFrame('p', 0, '\u001b[32mkeep\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    expect((el.shadowRoot!.querySelector('.row span') as HTMLElement).style.color).toBe('#0dbc79')
  })

  it('keeps stderr rows in the red family on all three palettes (3.4)', async () => {
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // Each palette ships its own red; the row-level rule is unchanged.
    expect(css).toContain('#f47174') // black --log-err
    expect(css).toContain('#b42318') // white --log-err
    expect(css).toContain('#a63d40') // cream --log-err
    expect(css).toMatch(/\.row\[data-stream='1'\]\s*\{[^}]*var\(--log-err\)/)

    // Switch to stderr: the row is tagged and a plain line owns no inline
    // colour, so it inherits the red row colour on every palette.
    const seg = el.shadowRoot!.querySelector('ak-segmented') as unknown as {
      shadowRoot: ShadowRoot
    }
    seg.shadowRoot.querySelectorAll<HTMLButtonElement>('button')[1]!.click()
    await vi.advanceTimersByTimeAsync(10)
    for (const palette of ['black', 'white', 'cream'] as const) {
      await selectPalette(palette)
      el.shadowRoot!.querySelectorAll('.row').forEach((n) => n.remove())
      ws.serverFrame(logFrame('p', 1, 'oops\n'))
      await vi.advanceTimersByTimeAsync(120)
      const row = el.shadowRoot!.querySelector('.row')!
      expect(row.getAttribute('data-stream')).toBe('1')
      expect((row.querySelector('span') as HTMLElement).style.color).toBe('')
    }
  })

  // -- webui-resilience-and-log-reading 4.1 / 4.2 --------------------------

  async function typeSearch(term: string): Promise<void> {
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input.search-input')!
    input.value = term
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await el.updateComplete
  }

  function activeRowText(): string | null {
    const mark = el.shadowRoot!.querySelector('mark[data-active]')
    return mark?.closest('.row')?.textContent ?? null
  }

  it('highlights every in-buffer match and jumps through them in order (4.1)', async () => {
    ws.serverFrame(logFrame('p', 0, 'foo bar foo\nfoo baz\nnothing\n'))
    await vi.advanceTimersByTimeAsync(120)
    const before = ws.sent.length
    await typeSearch('foo')
    // Search is purely local: no subscribe / unsubscribe frame reaches the wire.
    expect(ws.sent.length).toBe(before)
    // Three occurrences across two rows, all marked with text nodes.
    expect(el.shadowRoot!.querySelectorAll('mark').length).toBe(3)
    expect(el.shadowRoot!.querySelector('.search-count')!.textContent).toContain('3')
    // Buffer bound is untouched by search (all three lines remain counted).
    expect(el.shadowRoot!.querySelector('.meta')!.textContent).toContain('3 行')

    const next = el.shadowRoot!.querySelector<HTMLButtonElement>('button.search-nav.next')!
    const prev = el.shadowRoot!.querySelector<HTMLButtonElement>('button.search-nav.prev')!
    next.click()
    expect(activeRowText()).toBe('foo bar foo')
    next.click()
    expect(activeRowText()).toBe('foo bar foo')
    next.click()
    expect(activeRowText()).toBe('foo baz')
    // Wraps forward to the first, backwards to the last.
    next.click()
    expect(activeRowText()).toBe('foo bar foo')
    prev.click()
    expect(activeRowText()).toBe('foo baz')
  })

  it('exposes a toolbar search box and reports no matches honestly (4.1)', async () => {
    ws.serverFrame(logFrame('p', 0, 'alpha\nbeta\n'))
    await vi.advanceTimersByTimeAsync(120)
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input.search-input')!
    expect(input).not.toBeNull()
    expect(input.getAttribute('aria-label')).toBeTruthy()
    await typeSearch('zzz')
    expect(el.shadowRoot!.querySelectorAll('mark').length).toBe(0)
    expect(el.shadowRoot!.querySelector('.search-count')!.textContent).toContain('无匹配')
  })

  it('search and jump never pull the viewport back to the bottom (4.2)', async () => {
    const ROW = 24
    const scroller = el.shadowRoot!.querySelector('.scroller') as HTMLElement
    Object.defineProperty(scroller, 'scrollHeight', {
      configurable: true,
      get: () => scroller.querySelectorAll('.row, .gap-row').length * ROW,
    })
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, get: () => 200 })

    const lines = Array.from({ length: 50 }, (_, i) => (i % 5 === 0 ? `match ${i}` : `line ${i}`)).join('\n')
    ws.serverFrame(logFrame('p', 0, `${lines}\n`))
    await vi.advanceTimersByTimeAsync(120)
    // Give each row a readable offset so the jump can target it.
    ;[...scroller.querySelectorAll<HTMLElement>('.row')].forEach((row, i) => {
      Object.defineProperty(row, 'offsetTop', { configurable: true, get: () => i * ROW })
    })
    expect(el.following).toBe(true)

    // Pause mid-history, then search: the position is preserved and following
    // yields, never yanking the viewport to the newest line.
    scroller.scrollTop = 400
    await typeSearch('match')
    expect(el.following).toBe(false)
    expect(scroller.scrollTop).toBe(400)
    expect(scroller.scrollTop).not.toBe(scroller.scrollHeight)

    // Jumping targets the matched row, still not the bottom.
    el.shadowRoot!.querySelector<HTMLButtonElement>('button.search-nav.next')!.click()
    expect(activeRowText()).toBe('match 0')
    expect(scroller.scrollTop).toBe(0)
    expect(scroller.scrollTop).not.toBe(scroller.scrollHeight)
  })

  // -- webui-resilience-and-log-reading 5.1 / 5.2 / 6.1 --------------------

  it('copies the current buffer as plain text without ANSI (5.1)', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    })
    ws.serverFrame(logFrame('p', 0, '\u001b[32mfoo\u001b[0m bar\nplain\n\u001b[0Kkept\n'))
    await vi.advanceTimersByTimeAsync(120)
    el.shadowRoot!.querySelector<HTMLButtonElement>('button.copy')!.click()
    await vi.advanceTimersByTimeAsync(0)

    expect(writeText).toHaveBeenCalledTimes(1)
    const copied = writeText.mock.calls[0]![0] as string
    // Plain text: SGR and unsupported CSI alike are stripped for the clipboard.
    expect(copied).toBe('foo bar\nplain\nkept')
    expect(copied).not.toContain('\u001b')
    expect(copied).not.toContain('^[')
    // The UI marks the scope of the action.
    expect(el.shadowRoot!.querySelector('.buffer-note')!.textContent).toContain('当前缓冲')
    expect(el.shadowRoot!.querySelector('button.copy')!.getAttribute('title')).toContain('当前缓冲')
  })

  it('downloads the current buffer as raw bytes with ANSI intact and a named file (5.2)', async () => {
    let blob: Blob | null = null
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      value: vi.fn((b: Blob) => {
        blob = b
        return 'blob:test'
      }),
    })
    Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: vi.fn() })
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})

    ws.serverFrame(logFrame('p', 0, '\u001b[32mfoo\u001b[0m\n'))
    await vi.advanceTimersByTimeAsync(120)
    el.shadowRoot!.querySelector<HTMLButtonElement>('button.download')!.click()

    expect(blob).not.toBeNull()
    const content = await blob!.text()
    // Raw bytes: the escape sequences survive the round-trip.
    expect(content).toBe('\u001b[32mfoo\u001b[0m\n')
    const anchor = click.mock.instances[0] as HTMLAnchorElement
    expect(anchor.download).toMatch(/^p-stdout-\d{8}-\d{6}\.log$/)
    expect(el.shadowRoot!.querySelector('button.download')!.getAttribute('title')).toContain('当前缓冲')
  })

  it('names the effective byte budget from the program projection (6.1)', async () => {
    ws.serverFrame(
      snapshotFrame({
        daemonBytes: 2 * 1024 * 1024,
        programs: { p: 2 * 1024 * 1024 },
      }),
    )
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    const meta = el.shadowRoot!.querySelector('.meta')!.textContent!
    expect(meta).toContain('0 行')
    expect(meta).toContain('缓冲上限 2.0 MB')
  })

  it('shows the program override instead of the daemon default (webui-ui: 程序覆盖上限显示)', async () => {
    ws.serverFrame(
      snapshotFrame({
        daemonBytes: 2 * 1024 * 1024,
        programs: { p: 1024 * 1024 },
      }),
    )
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    const meta = el.shadowRoot!.querySelector('.meta')!.textContent!
    expect(meta).toContain('缓冲上限 1.0 MB')
    expect(meta).not.toContain('2.0 MB')
  })

  it('re-reads the byte budget when the viewed program changes', async () => {
    ws.serverFrame(
      snapshotFrame({
        daemonBytes: 2 * 1024 * 1024,
        programs: { p: 1024 * 1024, q: 3 * 1024 * 1024 },
      }),
    )
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('.meta')!.textContent).toContain('1.0 MB')
    el.program = 'q'
    await el.updateComplete
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('.meta')!.textContent).toContain('3.0 MB')
  })

  it('falls back to the daemon budget when the program field is missing (6.1)', async () => {
    ws.serverFrame(snapshotFrame({ daemonBytes: 4 * 1024 * 1024 }))
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    const meta = el.shadowRoot!.querySelector('.meta')!.textContent!
    expect(meta).toContain('4.0 MB')
  })

  it('omits the byte budget when the projection is missing (6.1)', async () => {
    ws.serverFrame(snapshotFrame())
    await vi.advanceTimersByTimeAsync(20)
    await el.updateComplete
    const meta = el.shadowRoot!.querySelector('.meta')!.textContent!
    expect(meta).toContain('0 行')
    expect(meta).not.toContain('缓冲上限')
  })
})
