// @vitest-environment happy-dom
//
// guard-remove-until-stopped 4.2 / 4.3: the App overview remove action —
// confirmation boundary, no request on cancel, 409 keeps the page with the
// daemon's blockers, success reports "no apply needed" and navigates away,
// and the sidebar/projection converge after the removal.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import '../views/app-overview.js'
import { AkAppOverview } from './app-overview.js'
import type { AkProgramTable } from '../components/program-table.js'
import type { AkAppCard } from '../components/app-card.js'
import { PROGRAM_COLUMNS } from '../components/program-columns.js'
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

function program(app: string, name: string, state = 'stopped'): ProgramInfo {
  return {
    app,
    name,
    state,
    pid: state === 'running' ? 42 : null,
    unhealthy: false,
    uptime_secs: 0,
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

function baseDoc(programs: ProgramInfo[]): StatusDoc {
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
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
    programs,
  }
}

function snapshotFrame(doc: StatusDoc): Uint8Array {
  const payload = encode(doc)
  const out = new Uint8Array(payload.length + 1)
  out[0] = MSG.SNAPSHOT
  out.set(payload, 1)
  return out
}

const REMOVED_RESULT = {
  app: 'alpha',
  config_path: '/apps/alpha.toml',
  deleted_file: true,
  kept_config: null,
  already_unregistered: false,
  programs: ['web', 'worker'],
  applied: true,
  result: 'app[alpha] removed (generated config file removed: /apps/alpha.toml); no apply needed',
}

describe('app overview remove action (guard-remove-until-stopped)', () => {
  let store: ConsoleStore
  let ws: FakeWebSocket
  let fetchMock: ReturnType<typeof vi.fn>

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    fetchMock = vi.fn()
    vi.stubGlobal('fetch', fetchMock)
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/app/alpha')
    store = new ConsoleStore()
    store.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(
      snapshotFrame(baseDoc([program('alpha', 'web'), program('alpha', 'worker'), program('beta', 'job')])),
    )
    await new Promise((r) => setTimeout(r, 0))
  })

  afterEach(() => {
    store.stop()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountOverview(app: string): Promise<AkAppOverview> {
    const el = document.createElement('ak-app-overview') as AkAppOverview
    el.store = store
    el.app = app
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function removeButton(el: AkAppOverview): HTMLButtonElement {
    const b = el.shadowRoot!.querySelector<HTMLButtonElement>('button[data-kind="remove"]')
    expect(b).not.toBeNull()
    return b!
  }

  /**
   * The store also probes `/api/mode` at start (add-dev-webui 7.1), so a
   * bare call-count assertion would see it. Count only the removal endpoint:
   * "exactly one removal request" is the contract these tests guard.
   */
  function removalCalls(): number {
    return fetchMock.mock.calls.filter(
      ([url]) => url === '/api/apps/alpha/remove',
    ).length
  }

  /** The shared confirmation layer's shadow root inside the view. */
  function confirmShadow(el: AkAppOverview): ShadowRoot {
    const layer = el.shadowRoot!.querySelector('ak-confirm') as unknown as {
      shadowRoot: ShadowRoot
    }
    expect(layer).not.toBeNull()
    return layer.shadowRoot
  }

  it('confirming cancel sends no request and changes nothing', async () => {
    const view = await mountOverview('alpha')
    const nativeConfirm = vi.fn()
    vi.stubGlobal('confirm', nativeConfirm)
    removeButton(view).click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete

    // The console's own layer names the app and the configuration boundary.
    const layer = confirmShadow(view)
    const text = layer.textContent!
    expect(text).toContain('移除 app「alpha」')
    expect(text).toContain('app_dir')
    expect(text).toContain('外部部署配置')
    expect(text).toContain('不会自动停止')
    expect(nativeConfirm).not.toHaveBeenCalled()
    expect(removalCalls()).toBe(0)

    layer.querySelector<HTMLButtonElement>('.confirm-cancel')!.click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete
    expect(removalCalls()).toBe(0)
    expect(view.shadowRoot!.querySelector('.remove-strip')).toBeNull()
    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['web', 'worker', 'job'])
    view.remove()
  })

  it('Escape cancels the removal layer, sends nothing and returns focus to the trigger', async () => {
    const view = await mountOverview('alpha')
    const trigger = removeButton(view)
    trigger.click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete
    expect(confirmShadow(view).querySelector('.overlay')).not.toBeNull()

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete

    expect(removalCalls()).toBe(0)
    expect(view.shadowRoot!.querySelector('ak-confirm')!.shadowRoot!.querySelector('.overlay')).toBeNull()
    expect(view.shadowRoot!.activeElement).toBe(trigger)
    view.remove()
  })

  it('a 409 shows the blocking reason and keeps the page and the app', async () => {
    const view = await mountOverview('alpha')
    fetchMock.mockResolvedValueOnce({
      ok: false,
      status: 409,
      json: async () => ({
        error:
          'app "alpha" still has live program(s): web (running); run `ak stop alpha` first, then remove',
      }),
    })
    removeButton(view).click()
    await new Promise((r) => setTimeout(r, 0))
    confirmShadow(view).querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete

    const [url, init] = fetchMock.mock.calls.find(
      ([u]) => u === '/api/apps/alpha/remove',
    ) as unknown as [string, RequestInit]
    expect(url).toBe('/api/apps/alpha/remove')
    expect(init.method).toBe('POST')
    // Exactly one removal request — never a stop+remove pair.
    expect(removalCalls()).toBe(1)

    const strip = view.shadowRoot!.querySelector('.remove-strip')
    expect(strip).not.toBeNull()
    expect(strip!.getAttribute('data-error')).toBe('true')
    expect(strip!.textContent).toContain('web (running)')
    expect(strip!.textContent).toContain('ak stop alpha')
    // The app is still projected and still navigable.
    expect(view.shadowRoot!.querySelector('h1')!.textContent).toContain('alpha')
    expect(store.getSnapshot().doc!.programs.some((p) => p.app === 'alpha')).toBe(true)
    view.remove()
  })

  it('success reports no-apply-needed, drops the app and navigates to a live overview', async () => {
    const view = await mountOverview('alpha')
    fetchMock.mockResolvedValueOnce({ ok: true, status: 200, json: async () => REMOVED_RESULT })
    removeButton(view).click()
    await new Promise((r) => setTimeout(r, 0))
    confirmShadow(view).querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete

    // The projection lost alpha's programs immediately (2xx is authoritative).
    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['job'])
    // The success text says no apply is needed and survives the navigation.
    const flash = store.flash
    expect(flash).not.toBeNull()
    expect(flash!.text).toContain('no apply needed')
    // Navigated to a still-available overview (beta), not the dead app.
    expect(location.pathname).toBe('/app/beta')
    view.remove()
  })

  it('removing the last app falls back to the dashboard', async () => {
    history.replaceState({}, '', '/app/alpha')
    const solo = await mountOverview('alpha')
    // Only alpha remains in the projection.
    ws.serverFrame(snapshotFrame(baseDoc([program('alpha', 'web')])))
    await new Promise((r) => setTimeout(r, 0))
    await solo.updateComplete
    fetchMock.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({ ...REMOVED_RESULT, programs: ['web'] }),
    })
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(true))
    removeButton(solo).click()
    await new Promise((r) => setTimeout(r, 0))
    confirmShadow(solo).querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await new Promise((r) => setTimeout(r, 0))
    expect(location.pathname).toBe('/')
    solo.remove()
  })

  it('a WS STATUS delta with `removed` drops stale programs from the projection', async () => {
    const text = new TextEncoder().encode(
      JSON.stringify({
        programs: [program('beta', 'job', 'running')],
        removed: ['web', 'worker'],
      }),
    )
    const frame = new Uint8Array(text.length + 1)
    frame[0] = MSG.STATUS
    frame.set(text, 1)
    ws.serverFrame(frame)
    await new Promise((r) => setTimeout(r, 0))
    await new Promise((r) => setTimeout(r, 0))

    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['job'])
    // Other apps are untouched.
    expect(store.getSnapshot().doc!.programs[0]!.app).toBe('beta')
  })
})

// webui-ui: App 概况 — the summary is the shared program table, status is a
// real Chinese badge, and the page head is the one routed-view structure.
describe('app overview program table (redesign)', () => {
  let store: ConsoleStore
  let ws: FakeWebSocket

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn())
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/app/alpha')
    store = new ConsoleStore()
    store.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    const sick = { ...program('alpha', 'sick', 'fatal'), fatal_reason: 'restart budget exhausted' }
    ws.serverFrame(
      snapshotFrame(
        baseDoc([
          program('alpha', 'web', 'running'),
          sick,
          program('alpha', 'worker', 'stopped'),
          program('beta', 'job', 'running'),
        ]),
      ),
    )
    await new Promise((r) => setTimeout(r, 0))
  })

  afterEach(() => {
    store.stop()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    history.replaceState({}, '', '/')
  })

  async function mount(): Promise<{ view: AkAppOverview; table: AkProgramTable }> {
    const view = document.createElement('ak-app-overview') as AkAppOverview
    view.store = store
    view.app = 'alpha'
    document.body.appendChild(view)
    await view.updateComplete
    const table = view.shadowRoot!.querySelector('ak-program-table') as AkProgramTable
    expect(table).not.toBeNull()
    await table.updateComplete
    return { view, table }
  }

  it('uses the shared table and renders every status cell with a Chinese badge', async () => {
    const { view, table } = await mount()
    // The legacy duplicated table/layout is gone.
    expect(view.shadowRoot!.querySelector('table')).toBeNull()
    expect(view.shadowRoot!.querySelector('.window-switch')).toBeNull()
    // The card head — not the table's title bar — carries the rate switch
    // (webui-ui: 速率窗口跟随表格 / 与总览卡片同构).
    const card = view.shadowRoot!.querySelector('ak-app-card') as AkAppCard
    expect(card).not.toBeNull()
    expect(card.shadowRoot!.querySelector('.card-title')!.textContent?.trim()).toBe('程序')
    expect(card.shadowRoot!.querySelector('.card-head slot[name="tools"]')).not.toBeNull()
    // The switch is slotted into the card head (a light-DOM child of the card).
    expect(card.querySelector('ak-rate-window[slot="tools"]')).not.toBeNull()
    expect(table.hasAttribute('card')).toBe(true)
    expect(table.shadowRoot!.querySelector('.table-head')).toBeNull()
    expect(table.shadowRoot!.querySelector('ak-rate-window')).toBeNull()
    // App ownership is the page title here: no redundant app column
    // (webui-ui: 不渲染冗余应用列).
    expect(
      [...table.shadowRoot!.querySelectorAll('thead th')].map((th) => th.textContent?.trim()),
    ).not.toContain('应用')
    expect(table.shadowRoot!.querySelectorAll('td.app-cell')).toHaveLength(0)

    const rows = [...table.shadowRoot!.querySelectorAll('tbody tr[data-program]')]
    expect(rows.map((r) => r.getAttribute('data-program'))).toEqual(['sick', 'web', 'worker'])
    const words = rows.map(
      (r) => r.querySelector('ak-status-badge')!.shadowRoot!.querySelector('.label')!.textContent,
    )
    expect(words).toEqual(['故障', '运行中', '已停止'])
    for (const word of words) expect(word && word.length).toBeGreaterThan(0)
    expect(rows.map((r) => r.getAttribute('data-fatal'))).toEqual(['true', 'false', 'false'])
    expect(table.shadowRoot!.textContent).toContain('restart budget exhausted')
    // Page-level summary alert so a fatal program is not only a tinted row.
    expect(view.shadowRoot!.querySelector('.callout-error')!.textContent).toContain('sick')
    view.remove()
  })

  it('shares the dashboard column grid (same widths for every column)', async () => {
    const { view, table } = await mount()
    const widths = [...table.shadowRoot!.querySelectorAll('colgroup col')].map((c) => [
      c.getAttribute('data-col'),
      c.getAttribute('style'),
    ])
    expect(widths).toEqual(PROGRAM_COLUMNS.map((c) => [c.key, c.width ? `width: ${c.width}` : null]))
    view.remove()
  })

  it('titles the app with its name, shows the full desc, and confirms removal by name', async () => {
    ws.serverFrame(
      snapshotFrame(
        baseDoc([
          {
            ...program('alpha', 'web', 'running'),
            description: '面向顾客的前端\n第二行说明',
          },
          program('beta', 'job', 'running'),
        ]),
      ),
    )
    await new Promise((r) => setTimeout(r, 0))
    await new Promise((r) => setTimeout(r, 0))
    const { view } = await mount()

    expect(view.shadowRoot!.querySelector('h1')!.textContent).toBe('alpha')
    expect(view.shadowRoot!.querySelector('.app-id')).toBeNull()
    expect(view.shadowRoot!.querySelector('h1')!.getAttribute('title')).toContain(
      '面向顾客的前端',
    )
    const desc = view.shadowRoot!.querySelector('.page-desc')!
    expect(desc.textContent).toContain('面向顾客的前端')
    expect(desc.textContent).toContain('第二行说明')
    // The line break is preserved by layout, not collapsed.
    const styleText = (AkAppOverview.styles as unknown as Array<{ cssText: string }>)
      .map((s) => s.cssText)
      .join('')
    expect(styleText).toContain('white-space: pre-wrap')

    // Routing/actions keep the app name.
    const nativeConfirm = vi.fn()
    vi.stubGlobal('confirm', nativeConfirm)
    view.shadowRoot!.querySelector<HTMLButtonElement>('button[data-kind="remove"]')!.click()
    await new Promise((r) => setTimeout(r, 0))
    await view.updateComplete
    const layer = view.shadowRoot!.querySelector('ak-confirm') as unknown as {
      shadowRoot: ShadowRoot
    }
    expect(layer.shadowRoot.textContent).toContain('移除 app「alpha」')
    layer.shadowRoot.querySelector<HTMLButtonElement>('.confirm-cancel')!.click()
    await new Promise((r) => setTimeout(r, 0))
    expect(nativeConfirm).not.toHaveBeenCalled()
    // The store's `/api/mode` probe may hit fetch; the removal endpoint must not.
    expect((fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.map((c) => c[0])).not.toContain(
      '/api/apps/alpha/remove',
    )
    view.remove()
  })

  it('keeps one page-head with equal-height controls and navigates from a row', async () => {
    const { view, table } = await mount()
    const head = view.shadowRoot!.querySelector('.page-head')
    expect(head).not.toBeNull()
    expect(head!.querySelector('h1')!.textContent).toContain('alpha')
    const remove = head!.querySelector('button[data-kind="remove"]')!
    expect(remove.classList.contains('btn')).toBe(true)
    expect(remove.classList.contains('btn-danger')).toBe(true)

    table.shadowRoot!.querySelector<HTMLElement>('tbody tr[data-program="web"] td.status')!.click()
    await new Promise((r) => setTimeout(r, 0))
    expect(location.pathname).toBe('/app/alpha/program/web')
    view.remove()
  })
})
