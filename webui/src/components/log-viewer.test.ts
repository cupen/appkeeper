// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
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

describe('ak-log-viewer', () => {
  let store: ConsoleStore
  let ws: FakeWebSocket
  let el: AkLogViewer

  beforeEach(async () => {
    localStorage.clear()
    vi.useFakeTimers()
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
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
    const buttons = el.shadowRoot!.querySelectorAll('.tabs button')
    ;(buttons[1] as HTMLButtonElement).click()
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
    const select = el.shadowRoot!.querySelector<HTMLSelectElement>('select.palette-select')!
    expect(select.value).toBe('black')
  })

  it('switches palettes immediately and persists the choice (webui-ui: 档位切换即时生效且持久)', async () => {
    const select = el.shadowRoot!.querySelector<HTMLSelectElement>('select.palette-select')!
    select.value = 'cream'
    select.dispatchEvent(new Event('change', { bubbles: true }))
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
    // The row counter is unaffected: 0 lines, buffer cap still named.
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

  it('themes the follow checkbox instead of the platform default', () => {
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('.follow input[type="checkbox"]')!
    expect(input).not.toBeNull()
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // The default control is replaced (appearance: none) and drawn from the
    // theme's accent token — no stray platform blue in either theme.
    expect(css).toMatch(/\.follow input\s*\{[^}]*appearance:\s*none/)
    expect(css).toMatch(/\.follow input:checked\s*\{[^}]*var\(--ak-accent-strong\)/)
    expect(css).not.toContain('accent-color')
  })

  it('puts the stdout/stderr tabs on the shared control baseline', () => {
    const css = (el.constructor as typeof AkLogViewer).styles.cssText as string
    // Tab group, follow label and palette select all take --ak-control-h, so
    // their text shares one baseline (webui-visual-system: 控件同源).
    expect(css).toMatch(/\.tabs\s*\{[^}]*height:\s*var\(--ak-control-h\)/)
    expect(css).toMatch(/\.tabs button\s*\{[^}]*height:\s*100%/)
    expect(css).toMatch(/\.follow\s*\{[^}]*height:\s*var\(--ak-control-h\)/)
    expect(css).toMatch(/\.palette select\s*\{[^}]*height:\s*var\(--ak-control-h\)/)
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
})
