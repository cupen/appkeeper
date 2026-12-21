// @vitest-environment happy-dom
//
// webui-ui: pending 变更提示与 apply 操作 — component-level interaction
// tests mirroring the acceptance checklist (F) against the real Lit
// components with a fake transport. The full-browser pass lives in
// `cargo run -p xtask --ak- e2e` (playwright).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import './overview-bar.js'
import '../views/app-overview.js'
import type { AkOverviewBar } from './overview-bar.js'
import type { AkAppOverview } from '../views/app-overview.js'
import type { AkProgramTable } from './program-table.js'
import { ConsoleStore } from '../lib/store.js'
import { MSG, type ProgramInfo, type StatusDoc } from '../lib/types.js'
import { encode } from '@msgpack/msgpack'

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

function program(app: string, name: string, state = 'running'): ProgramInfo {
  return {
    app,
    name,
    state,
    pid: state === 'running' ? 42 : null,
    unhealthy: false,
    uptime_secs: 120,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: null,
    mem_bytes: null,
    log_rate: {
      out: { w1: 0, w10: 0, w60: 0, w300: 0 },
      err: { w1: 0, w10: 0, w60: 0, w300: 0 },
    },
    command: 'sleep 300',
    args: [],
    work_dir: '',
  }
}

function emptyPending(): StatusDoc['pending'] {
  return { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] }
}

function snapshotFrame(doc: StatusDoc): Uint8Array {
  const payload = encode(doc)
  const out = new Uint8Array(payload.length + 1)
  out[0] = MSG.SNAPSHOT
  out.set(payload, 1)
  return out
}

/** STATUS frame as the server sends it: JSON text {programs, pending?}. */
function statusFrame(programs: ProgramInfo[], pending?: StatusDoc['pending']): Uint8Array {
  const obj: Record<string, unknown> = { programs }
  if (pending) obj['pending'] = pending
  const text = new TextEncoder().encode(JSON.stringify(obj))
  const out = new Uint8Array(text.length + 1)
  out[0] = MSG.STATUS
  out.set(text, 1)
  return out
}

function baseDoc(): StatusDoc {
  return {
    daemon: {
      version: '0.1.0',
      build: {
        git_commit: '02d37e02dedc',
        built_at: '2026-01-01T00:00:00Z',
        target: 'x86_64-unknown-linux-gnu',
        rustc: 'rustc 1.90.0 (0000000 2026-01-01)',
      },
      socket: '/run/appkeeper/1000/ak.sock',
      port: 9877,
      apps: 2,
      system: { cpu_percent: 5, mem_used_bytes: 1, mem_total_bytes: 2 },
      monitor_interval: 1,
      uptime_secs: 10,
      config_source: '/t',
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    pending: emptyPending(),
    programs: [program('alpha', 'web'), program('alpha', 'worker'), program('beta', 'job')],
  }
}

describe('pending + apply UI (webui-ui: pending 变更提示与 apply 操作)', () => {
  let store: ConsoleStore
  let ws: FakeWebSocket
  let fetchMock: ReturnType<typeof vi.fn>

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    fetchMock = vi.fn().mockResolvedValue({ ok: true, json: async () => baseDoc() })
    vi.stubGlobal('fetch', fetchMock)
    FakeWebSocket.instances = []
    store = new ConsoleStore()
    store.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(snapshotFrame(baseDoc()))
    await new Promise((r) => setTimeout(r, 0))
  })

  afterEach(() => {
    store.stop()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountBar(): Promise<AkOverviewBar> {
    const el = document.createElement('ak-overview-bar') as AkOverviewBar
    el.store = store
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  async function mountOverview(app: string): Promise<AkAppOverview> {
    const el = document.createElement('ak-app-overview') as AkAppOverview
    el.store = store
    el.app = app
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  /** The shared program table lives one shadow root deeper than the view. */
  function tableOf(view: AkAppOverview): AkProgramTable {
    const table = view.shadowRoot!.querySelector('ak-program-table')
    expect(table).not.toBeNull()
    return table as AkProgramTable
  }

  function tableShadow(view: AkAppOverview): ShadowRoot {
    return tableOf(view).shadowRoot!
  }

  /** The shared confirmation layer's shadow root inside one surface. */
  function confirmShadow(host: AkOverviewBar | AkAppOverview): ShadowRoot {
    const layer = host.shadowRoot!.querySelector('ak-confirm') as unknown as {
      shadowRoot: ShadowRoot
    }
    expect(layer).not.toBeNull()
    return layer.shadowRoot
  }

  function flushFrames(): Promise<void> {
    return new Promise((r) => setTimeout(r, 0))
  }

  it('badge appears when a pending change arrives over WS and disappears after apply', async () => {
    const bar = await mountBar()
    expect(bar.shadowRoot!.querySelector('.pending')).toBeNull()

    // Disk edit detected server-side → pending delta.
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [{ app: 'alpha', program: 'worker', running: true }],
    }))
    await flushFrames()
    await bar.updateComplete
    await bar.updateComplete

    const strip = bar.shadowRoot!.querySelector('.pending')
    expect(strip).not.toBeNull()
    expect(strip!.textContent).toContain('待应用变更')
    expect(strip!.textContent).toContain('1 个程序配置有变化')

    // Apply opens the console's own layer: nothing is sent before the
    // confirm button, and the request names the scope and --restart state.
    const nativeConfirm = vi.fn()
    vi.stubGlobal('confirm', nativeConfirm)
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ result: 'changed:\n  alpha.worker -> update-and-restart' }),
    })
    bar.shadowRoot!.querySelector<HTMLButtonElement>('.pending button')!.click()
    await flushFrames()
    const layer = confirmShadow(bar)
    expect(layer.querySelector('.confirm-text')!.textContent).toContain('应用全部待应用变更')
    expect(layer.textContent).toContain('范围：全部应用')
    expect(layer.textContent).toContain('--restart 状态：关')
    expect(nativeConfirm).not.toHaveBeenCalled()
    expect(fetchMock).not.toHaveBeenCalledWith('/api/apply', expect.anything())

    layer.querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await flushFrames()
    await bar.updateComplete

    const [url, init] = fetchMock.mock.calls.at(-1) as unknown as [string, RequestInit]
    expect(url).toBe('/api/apply')
    expect(JSON.parse(String(init.body))).toEqual({ restart: false })
    expect(bar.shadowRoot!.textContent).toContain('update-and-restart')
    expect(nativeConfirm).not.toHaveBeenCalled()

    ws.serverFrame(statusFrame([], emptyPending()))
    await flushFrames()
    await bar.updateComplete
    await bar.updateComplete
    // The strip host may stay up to show the result text, but the badge and
    // the count are gone — pending is cleared.
    expect(bar.shadowRoot!.querySelector('.pending .badge')).toBeNull()
    expect(bar.shadowRoot!.textContent).not.toContain('待应用变更')
    bar.remove()
  })

  it('apply is a no-op click without confirmation (user declines)', async () => {
    const bar = await mountBar()
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [{ app: 'alpha', program: 'web', running: true }],
    }))
    await flushFrames()
    await bar.updateComplete
    await bar.updateComplete

    bar.shadowRoot!.querySelector<HTMLButtonElement>('.pending button')!.click()
    await flushFrames()
    confirmShadow(bar).querySelector<HTMLButtonElement>('.confirm-cancel')!.click()
    await flushFrames()
    expect(fetchMock).not.toHaveBeenCalledWith('/api/apply', expect.anything())
    bar.remove()
  })

  it('Esc cancels the apply layer with no request and returns focus to the trigger', async () => {
    const bar = await mountBar()
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [{ app: 'alpha', program: 'web', running: true }],
    }))
    await flushFrames()
    await bar.updateComplete
    await bar.updateComplete

    const trigger = bar.shadowRoot!.querySelector<HTMLButtonElement>('.pending button')!
    trigger.click()
    await flushFrames()
    expect(confirmShadow(bar).querySelector('.overlay')).not.toBeNull()

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushFrames()

    expect(fetchMock).not.toHaveBeenCalledWith('/api/apply', expect.anything())
    expect(bar.shadowRoot!.querySelector('ak-confirm')!.shadowRoot!.querySelector('.overlay')).toBeNull()
    expect(bar.shadowRoot!.activeElement).toBe(trigger)
    bar.remove()
  })

  it('app overview marks changed rows and scopes its apply to that app only', async () => {
    const view = await mountOverview('alpha')
    expect(tableShadow(view).querySelector('.changed-mark')).toBeNull()

    // Both alpha and beta have pending changes.
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [
        { app: 'alpha', program: 'worker', running: true },
        { app: 'beta', program: 'job', running: true },
      ],
    }))
    await flushFrames()
    await view.updateComplete
    await tableOf(view).updateComplete

    // Only alpha rows carry the mark.
    const marks = tableShadow(view).querySelectorAll('.changed-mark')
    expect(marks).toHaveLength(1)
    expect(marks[0]!.closest('tr')!.textContent).toContain('worker')

    // App-scope apply: the layer names the app and the scope, then sends
    // only this app.
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ result: 'changed:\n  alpha.worker -> update-and-restart' }),
    })
    const nativeConfirm = vi.fn()
    vi.stubGlobal('confirm', nativeConfirm)
    view.shadowRoot!.querySelector<HTMLButtonElement>('.apply-strip button')!.click()
    await flushFrames()
    const layer = confirmShadow(view)
    expect(layer.querySelector('.confirm-text')!.textContent).toContain('app「alpha」')
    expect(layer.textContent).toContain('范围：仅此应用')
    expect(layer.textContent).toContain('--restart 状态：关')
    expect(fetchMock).not.toHaveBeenCalledWith('/api/apply', expect.anything())
    layer.querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await flushFrames()
    await view.updateComplete

    const [url, init] = fetchMock.mock.calls.at(-1) as unknown as [string, RequestInit]
    expect(url).toBe('/api/apply')
    expect(JSON.parse(String(init.body))).toEqual({ restart: false, app: 'alpha' })
    expect(view.shadowRoot!.textContent).toContain('update-and-restart')
    expect(nativeConfirm).not.toHaveBeenCalled()

    // Server applies alpha only → beta stays pending; the strip is still up
    // for the other app's change even though alpha's rows cleared.
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [{ app: 'beta', program: 'job', running: true }],
    }))
    await flushFrames()
    await view.updateComplete
    await tableOf(view).updateComplete
    expect(view.shadowRoot!.querySelector('.apply-strip')).not.toBeNull()
    expect(tableShadow(view).querySelector('.changed-mark')).toBeNull()
    view.remove()
  })

  it('apply failure surfaces the API error instead of a silent pass', async () => {
    const view = await mountOverview('beta')
    ws.serverFrame(statusFrame([], {
      ...emptyPending(),
      programs: [{ app: 'beta', program: 'job', running: true }],
    }))
    await flushFrames()
    await view.updateComplete
    await view.updateComplete

    fetchMock.mockResolvedValueOnce({
      ok: false,
      json: async () => ({ error: 'apply aborted, daemon config invalid' }),
    })
    view.shadowRoot!.querySelector<HTMLButtonElement>('.apply-strip button')!.click()
    await flushFrames()
    confirmShadow(view).querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await flushFrames()
    await view.updateComplete

    const feedback = view.shadowRoot!.querySelector('.apply-strip .feedback')
    expect(feedback).not.toBeNull()
    expect(feedback!.getAttribute('data-error')).toBe('true')
    expect(feedback!.textContent).toContain('daemon config invalid')
    view.remove()
  })
})
