// @vitest-environment happy-dom
//
// webui-ui: 全局程序总览 (webui-overview-redesign 5.2 / 5.3) — the overview is
// a health summary bar plus one `ak-app-card` per app and one for the
// standalone programs. Cards lead with the worst state, then by app name; the
// single rate-window switch sits at page level and covers every card.

import { afterEach, describe, expect, it, vi } from 'vitest'
import './dashboard.js'
import type { AkDashboard } from './dashboard.js'
import type { AkAppCard } from '../components/app-card.js'
import type { AkHealthSummary } from '../components/health-summary.js'
import type { AkProgramTable } from '../components/program-table.js'
import type { AkRateWindow } from '../components/rate-window.js'
import { ConsoleStore } from '../lib/store.js'
import { MSG, type MetricsHistoryDoc, type ProgramInfo, type StatusDoc } from '../lib/types.js'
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
  serverClose(): void {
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

function frame(type: number, doc: unknown): Uint8Array {
  const payload = encode(doc)
  const out = new Uint8Array(payload.length + 1)
  out[0] = type
  out.set(payload, 1)
  return out
}

function program(
  app: string,
  name: string,
  state: string,
  fatalReason: string | null = null,
): ProgramInfo {
  return {
    app,
    name,
    state,
    pid: state === 'running' ? 123 : null,
    unhealthy: false,
    uptime_secs: 1,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    fatal_reason: fatalReason,
    wait_reason: null,
    cpu_percent: null,
    mem_bytes: null,
    log_rate: {
      out: { w1: 1, w10: 2, w60: 3, w300: 4 },
      err: { w1: 0, w10: 0, w60: 0, w300: 0 },
    },
    command: 'x',
    args: [],
    work_dir: '',
  }
}

function standalone(name: string, state: string, fatal = null): ProgramInfo {
  return { ...program('', name, state, fatal), standalone: true }
}

function doc(programs: ProgramInfo[], pending?: Partial<StatusDoc['pending']>): StatusDoc {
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
      system: { cpu_percent: 3, mem_used_bytes: 1, mem_total_bytes: 2 },
      monitor_interval: 1,
      uptime_secs: 5,
      config_source: '/t',
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    pending: {
      programs: [],
      apps_added: [],
      apps_removed: [],
      daemon_hints: [],
      errors: [],
      ...pending,
    },
    programs,
  }
}

function healthyDoc(): StatusDoc {
  return doc([
    program('alpha', 'web', 'running'),
    program('demo', 'healthy', 'running'),
    program('demo', 'waiting', 'backoff'),
    program('demo', 'sick', 'fatal', 'start failed 5 times'),
    standalone('npx', 'stopped'),
  ])
}

function metricsDoc(): MetricsHistoryDoc {
  return {
    seq: 3,
    step_ms: 1000,
    system: { ts: [1000, 2000, 3000], cpu: [1, 2, 3], mem_used: [1, 2, 3], mem_total: [9, 9, 9] },
    programs: [
      {
        name: 'web',
        ts: [1000, 2000, 3000],
        cpu: [1, 2, 3],
        mem: [3, 4, 5],
        log_ts: [1000, 2000, 3000],
        out: [0, 1, 2],
        err: [0, 0, 0],
      },
    ],
  }
}

describe('dashboard (health summary + app cards)', () => {
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    history.replaceState({}, '', '/')
  })

  function freshStore(payload: StatusDoc = healthyDoc()): { store: ConsoleStore; ws: FakeWebSocket } {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, json: async () => payload }))
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/')
    const store = new ConsoleStore()
    store.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    return { store, ws }
  }

  async function mount(store: ConsoleStore): Promise<AkDashboard> {
    const el = document.createElement('ak-dashboard') as AkDashboard
    el.store = store
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  async function withSnapshot(
    payload: StatusDoc = healthyDoc(),
  ): Promise<{ store: ConsoleStore; ws: FakeWebSocket; el: AkDashboard }> {
    const { store, ws } = freshStore(payload)
    const el = await mount(store)
    ws.serverFrame(frame(MSG.SNAPSHOT, payload))
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    return { store, ws, el }
  }

  function cards(el: AkDashboard): AkAppCard[] {
    return [...el.shadowRoot!.querySelectorAll('ak-app-card')] as AkAppCard[]
  }

  function headings(el: AkDashboard): string[] {
    return cards(el).map(
      (c) => c.shadowRoot!.querySelector('.card-title')!.textContent?.trim() ?? '',
    )
  }

  function tableOf(card: AkAppCard): AkProgramTable {
    return card.querySelector('ak-program-table') as AkProgramTable
  }

  function rows(card: AkAppCard): HTMLElement[] {
    return [
      ...tableOf(card).shadowRoot!.querySelectorAll<HTMLElement>('tbody tr[data-program]'),
    ]
  }

  function summary(el: AkDashboard): AkHealthSummary {
    return el.shadowRoot!.querySelector('ak-health-summary') as AkHealthSummary
  }

  function counts(el: AkDashboard): string[] {
    return [...summary(el).shadowRoot!.querySelectorAll('.count .n')].map(
      (n) => n.textContent ?? '',
    )
  }

  it('puts the health summary bar above the cards, counting standalone programs too', async () => {
    const { store, el } = await withSnapshot()
    const s = summary(el)
    expect(s).not.toBeNull()
    // running web + healthy, backoff waiting, fatal sick, exited/stopped npx.
    expect(counts(el)).toEqual(['2', '1', '1', '1'])
    // The summary sits before the first card.
    const first = cards(el)[0]!
    expect(s.compareDocumentPosition(first) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    // No history yet → placeholders, never a flat zero line
    // (webui-ui: 无历史时不伪造).
    for (const spark of s.shadowRoot!.querySelectorAll('ak-sparkline')) {
      expect(spark.getAttribute('data-empty')).toBe('true')
    }
    store.stop()
    el.remove()
  })

  it('renders one card per app, worst state first, then the standalone card last', async () => {
    const { store, el } = await withSnapshot()
    // demo holds the fatal program → its card leads; alpha is healthy; the
    // standalone card closes the list (no forged app name).
    expect(headings(el)).toEqual(['demo', 'alpha', '散装程序'])
    expect(cards(el).map((c) => c.shadowRoot!.querySelector('.card')!.getAttribute('data-app'))).toEqual([
      'demo',
      'alpha',
      'standalone',
    ])
    // Card heads carry the count and the distribution.
    expect(
      cards(el).map((c) => c.shadowRoot!.querySelector('.count')!.textContent?.trim()),
    ).toEqual(['3 个程序', '1 个程序', '1 个程序'])
    expect(
      [...cards(el)[0]!.shadowRoot!.querySelectorAll('.dist-item')].map(
        (i) => i.getAttribute('data-state'),
      ),
    ).toEqual(['fatal', 'backoff', 'running'])
    // Rows inside a card: fatal, then backoff, then running.
    expect(rows(cards(el)[0]!).map((r) => r.getAttribute('data-program'))).toEqual([
      'sick',
      'waiting',
      'healthy',
    ])
    expect(tableOf(cards(el)[0]!).shadowRoot!.textContent).toContain('start failed 5 times')
    store.stop()
    el.remove()
  })

  it('keeps one page-level rate switch and no switch inside the card bodies', async () => {
    const { store, el } = await withSnapshot()
    expect(el.shadowRoot!.querySelectorAll('ak-rate-window')).toHaveLength(1)
    // The single switch is page-level, not card-owned
    // (webui-ui: 单一速率窗口控件 / 卡片自身不带速率控件).
    expect(el.shadowRoot!.querySelectorAll('ak-app-card ak-rate-window')).toHaveLength(0)
    for (const card of cards(el)) {
      expect(tableOf(card).shadowRoot!.querySelector('.table-head')).toBeNull()
      expect(tableOf(card).shadowRoot!.querySelector('ak-rate-window')).toBeNull()
    }
    // Switching it re-reads every card's rate column at once.
    const rateOf = (card: AkAppCard, index: number): string =>
      rows(card)[index]!.querySelectorAll('td')[6]!.textContent?.trim() ?? ''
    expect(rateOf(cards(el)[0]!, 2)).toBe('2.0/s')
    const host = el.shadowRoot!.querySelector('ak-rate-window') as AkRateWindow
    const select = host.shadowRoot!.querySelector('ak-select.rate-select') as unknown as {
      value: string
      dispatchEvent(e: Event): boolean
    }
    select.value = '60'
    select.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    expect(rateOf(cards(el)[0]!, 2)).toBe('3.0/s')
    store.stop()
    el.remove()
  })

  it('feeds the summary system trend and the row trends from the retained history', async () => {
    const { store, ws, el } = await withSnapshot()
    ws.serverFrame(frame(MSG.METRICS_HISTORY, metricsDoc()))
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    const systemSparks = [...summary(el).shadowRoot!.querySelectorAll('ak-sparkline')]
    expect(systemSparks).toHaveLength(2)
    expect(systemSparks.map((s) => s.getAttribute('data-empty'))).toEqual(['false', 'false'])
    // alpha's web has CPU + memory trends; programs without history keep none.
    const webCard = cards(el).find(
      (c) => c.shadowRoot!.querySelector('.card')!.getAttribute('data-app') === 'alpha',
    )!
    expect(rows(webCard)[0]!.querySelectorAll('ak-sparkline')).toHaveLength(2)
    expect(rows(webCard)[0]!.querySelector('ak-sparkline')!.getAttribute('data-empty')).toBe('false')
    store.stop()
    el.remove()
  })

  it('counts pending changes in the summary', async () => {
    const payload = doc(healthyDoc().programs, {
      programs: [{ app: 'demo', program: 'sick', running: false }],
      daemon_hints: ['hint'],
    })
    const { store, el } = await withSnapshot(payload)
    expect(summary(el).shadowRoot!.querySelector('.pending .n')!.textContent).toBe('2')
    store.stop()
    el.remove()
  })

  it('renders no app column in any card', async () => {
    const { store, el } = await withSnapshot()
    for (const card of cards(el)) {
      const labels = [...tableOf(card).shadowRoot!.querySelectorAll('thead th')].map((th) =>
        (th.textContent ?? '').trim(),
      )
      expect(labels).not.toContain('应用')
      expect(tableOf(card).shadowRoot!.querySelectorAll('td.app-cell')).toHaveLength(0)
    }
    store.stop()
    el.remove()
  })

  it('navigates to the program detail from a card row (standalone included)', async () => {
    const { store, el } = await withSnapshot()
    rows(cards(el)[0]!)[0]!.querySelector<HTMLElement>('td.status')!.click()
    await new Promise((r) => setTimeout(r, 0))
    expect(location.pathname).toBe('/app/demo/program/sick')

    rows(cards(el)[2]!)[0]!.querySelector<HTMLElement>('td.status')!.click()
    await new Promise((r) => setTimeout(r, 0))
    expect(location.pathname).toBe('/program/npx')
    store.stop()
    el.remove()
  })

  it('shows the empty state when no app is registered', async () => {
    const { store, el } = await withSnapshot(doc([]))
    expect(el.shadowRoot!.querySelectorAll('ak-app-card')).toHaveLength(0)
    expect(el.shadowRoot!.querySelector('.empty')!.textContent).toContain('还没有应用')
    store.stop()
    el.remove()
  })

  it('keeps the data when the socket dies (the banner lives in the shell)', async () => {
    const { store, ws, el } = await withSnapshot()
    ws.serverClose()
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete

    // The degraded-transport prompt is shell-level (webui-resilience D1);
    // the dashboard keeps rendering the last known cards.
    expect(el.shadowRoot!.querySelector('.banner')).toBeNull()
    expect(cards(el)).toHaveLength(3)
    store.stop()
    el.remove()
  })
})
