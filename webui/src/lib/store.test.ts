// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ConsoleStore } from './store.js'
import {
  MSG,
  type ConsoleMode,
  type MetricsHistoryDoc,
  type ProgramInfo,
  type ProgramSeries,
  type StatusDoc,
} from './types.js'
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

function frameFor(type: number, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(payload.length + 1)
  out[0] = type
  out.set(payload, 1)
  return out
}

function doc(programs: ProgramInfo[]): StatusDoc {
  return {
    daemon: {
      version: 't',
      build: {
        git_commit: 't',
        built_at: '2026-01-01T00:00:00Z',
        target: 'x86_64-unknown-linux-gnu',
        rustc: 'rustc 1.90.0 (0000000 2026-01-01)',
      },
      socket: '/t/ak.sock',
      port: 1,
      apps: 1,
      system: { cpu_percent: 1, mem_used_bytes: 1, mem_total_bytes: 2 },
      monitor_interval: 1,
      uptime_secs: 1,
      config_source: '/t',
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    programs,
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
  }
}

function prog(name: string, overrides: Partial<ProgramInfo> = {}): ProgramInfo {
  return {
    app: 'a',
    name,
    state: 'running',
    pid: 1,
    unhealthy: false,
    uptime_secs: 1,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: null,
    mem_bytes: null,
    log_rate: { out: { w1: 0, w10: 0, w60: 0, w300: 0 }, err: { w1: 0, w10: 0, w60: 0, w300: 0 } },
    command: 'true',
    args: [],
    work_dir: '',
    ...overrides,
  }
}

describe('store', () => {
  beforeEach(() => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    // Default probe answer: no `/api/mode` network attempt in tests that do
    // not care about the host. Tests that need a real stub re-stub below.
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    localStorage.clear()
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  function openStore(): { store: ConsoleStore; ws: FakeWebSocket } {
    const store = new ConsoleStore()
    store.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    return { store, ws }
  }

  it('probes /api/mode once and converges dev / daemon / unknown / failure (7.1)', async () => {
    const cases: Array<[string, () => Promise<unknown>, ConsoleMode]> = [
      ['dev', async () => ({ ok: true, json: async () => ({ mode: 'dev' }) }), 'dev'],
      ['daemon', async () => ({ ok: true, json: async () => ({ mode: 'daemon' }) }), 'daemon'],
      ['unknown', async () => ({ ok: true, json: async () => ({ mode: 'weird' }) }), 'daemon'],
      [
        'failure',
        async () => {
          throw new Error('connection refused')
        },
        'daemon',
      ],
    ]
    for (const [name, impl, want] of cases) {
      FakeWebSocket.instances = []
      const fetchMock = vi.fn().mockImplementation(impl)
      vi.stubGlobal('fetch', fetchMock)
      const store = new ConsoleStore()
      store.start()
      await new Promise((r) => setTimeout(r, 0))
      expect(store.getSnapshot().mode, name).toBe(want)
      // The probe is credential-exempt and same-origin; a failure never gates.
      expect(fetchMock).toHaveBeenCalledWith('/api/mode', { credentials: 'same-origin' })
      store.stop()
    }
  })

  it('merges snapshot and deltas, sorted by app/name', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('b'), prog('a')]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.getSnapshot().transport).toBe('live')
    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['a', 'b'])

    // delta replaces by name, keeps the daemon block
    const changed = prog('b', { state: 'backoff', cpu_percent: 9.9 })
    ws.serverFrame(frameFor(MSG.STATUS, encode([changed] as never)))
    await new Promise((r) => setTimeout(r, 0))
    const after = store.getSnapshot().doc!
    expect(after.programs.find((p) => p.name === 'b')!.state).toBe('backoff')
    expect(after.programs.find((p) => p.name === 'b')!.cpu_percent).toBe(9.9)
    expect(after.programs.find((p) => p.name === 'a')!.state).toBe('running')
    expect(after.daemon.version).toBe('t')
    store.stop()
  })

  it('falls back to polling when the socket drops, and flags offline when the API dies', async () => {
    vi.useFakeTimers()
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => doc([prog('a'), prog('new')]),
    })
    vi.stubGlobal('fetch', fetchMock)
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('a')]) as never)))
    await vi.advanceTimersByTimeAsync(1)
    ws.serverClose() // WS down → degraded polling
    await vi.advanceTimersByTimeAsync(1)
    expect(store.getSnapshot().transport).toBe('poll')

    // Poll succeeds → doc refreshed from /api/overview (apiFetch sends the
    // request same-origin so the session cookie rides along).
    await vi.advanceTimersByTimeAsync(3000)
    expect(fetchMock).toHaveBeenCalledWith('/api/overview', { credentials: 'same-origin' })
    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['a', 'new'])

    // Poll fails → offline banner state; doc retained (stale but present).
    fetchMock.mockRejectedValueOnce(new Error('refused'))
    await vi.advanceTimersByTimeAsync(3000)
    expect(store.getSnapshot().transport).toBe('offline')
    expect(store.getSnapshot().doc).not.toBeNull()

    // WS back → live again.
    const ws2 = FakeWebSocket.instances.at(-1)!
    ws2.serverOpen()
    ws2.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('a')]) as never)))
    await vi.advanceTimersByTimeAsync(1)
    expect(store.getSnapshot().transport).toBe('live')
    store.stop()
    vi.useRealTimers()
  })

  it('fans out log frames and gaps to viewers, batching per microtask', async () => {
    const { store, ws } = openStore()
    const seen: string[] = []
    const gaps: number[] = []
    store.onLogFrame((f) => seen.push(`${f.program}/${f.stream}:${f.text}`))
    store.onGap((_p, _s, n) => gaps.push(n))
    store.subscribeLogs('p', 0)

    const logFrame = (text: string): Uint8Array => {
      const name = new TextEncoder().encode('p')
      const body = new TextEncoder().encode(text)
      const out = new Uint8Array(1 + 2 + name.length + 1 + body.length)
      let i = 0
      out[i++] = MSG.LOG
      out[i++] = name.length >> 8
      out[i++] = name.length & 0xff
      out.set(name, i)
      i += name.length
      out[i++] = 0
      out.set(body, i)
      return out
    }
    const gapFrame = (): Uint8Array => {
      const name = new TextEncoder().encode('p')
      const out = new Uint8Array(1 + 2 + name.length + 1 + 8)
      let i = 0
      out[i++] = MSG.LOG_GAP
      out[i++] = name.length >> 8
      out[i++] = name.length & 0xff
      out.set(name, i)
      i += name.length
      out[i++] = 0
      new DataView(out.buffer).setBigUint64(i, 42n)
      return out
    }

    ws.serverFrame(logFrame('one\n'))
    ws.serverFrame(logFrame('two\n'))
    ws.serverFrame(gapFrame())
    await new Promise((r) => setTimeout(r, 0))
    expect(seen).toEqual(['p/0:one\n', 'p/0:two\n'])
    expect(gaps).toEqual([42])
    // The subscription action reached the server as JSON.
    expect(JSON.parse(new TextDecoder().decode(ws.sent[0]!))).toEqual({
      action: 'subscribe',
      program: 'p',
      stream: 'out',
    })
    store.unsubscribeLogs('p', 0)
    expect(ws.sent.at(-1)!.constructor).toBe(Uint8Array)
    store.stop()
  })

  it('keeps refresh preference in sync (webui-ui: 刷新频率控制)', () => {
    const { store } = openStore()
    expect(store.refreshInterval).toBe(3000)
    store.setRefreshInterval(5000)
    expect(store.refreshInterval).toBe(5000)
    expect(localStorage.getItem('ak.refresh_ms')).toBe('5000')
    store.stop()
  })
  it('tracks pending changes from snapshot and STATUS deltas (apply-workflow)', async () => {
    const { store, ws } = openStore()
    const withPending = doc([prog('a')])
    withPending.pending = {
      programs: [{ app: 'a', program: 'p1', running: true }],
      apps_added: ['b'],
      apps_removed: [],
      daemon_hints: [],
      errors: [],
    }
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(withPending as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.pending.programs).toEqual([{ app: 'a', program: 'p1', running: true }])
    expect(store.pending.apps_added).toEqual(['b'])

    // A pending-clearing delta (post-apply) empties the projection. The
    // server sends STATUS as JSON text ({programs, pending}).
    const cleared = doc([prog('a')])
    const payload = JSON.stringify({ programs: [], pending: cleared.pending })
    ws.serverFrame(frameFor(MSG.STATUS, new TextEncoder().encode(payload) as never))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.pending.programs).toEqual([])
    store.stop()
  })

  it('apply() posts the scope to /api/apply and surfaces the result', async () => {
    const { store } = openStore()
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        json: async () => ({ result: 'applied: 1 program change(s)' }),
      })
      .mockResolvedValueOnce({ ok: true, json: async () => doc([prog('a')]) })
    vi.stubGlobal('fetch', fetchMock)
    const msg = await store.apply({ app: 'demo', restart: true })
    expect(msg).toContain('applied')
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('/api/apply')
    expect(JSON.parse(String(init.body))).toEqual({ restart: true, app: 'demo' })
    store.stop()
  })

  it('programAction() posts to the program endpoint and surfaces the result', async () => {
    const { store } = openStore()
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({ result: 'stopped web' }),
    })
    vi.stubGlobal('fetch', fetchMock)
    const msg = await store.programAction('web', 'stop')
    expect(msg).toBe('stopped web')
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('/api/programs/web/stop')
    expect(init.method).toBe('POST')
    store.stop()
  })

  // -- refine-webui-visual-actions 3.1: custom action outcomes ---------------

  function actionBody(overrides: Record<string, unknown> = {}) {
    return {
      program: 'web',
      action: 'poke',
      exit_code: 0,
      duration_ms: 12,
      timed_out: false,
      output: 'hello\n',
      ...overrides,
    }
  }

  it('runAction() records a success with duration and output tail', async () => {
    const { store } = openStore()
    const fetchMock = vi.fn().mockResolvedValue({ ok: true, json: async () => actionBody() })
    vi.stubGlobal('fetch', fetchMock)

    const pending = store.runAction('web', 'poke')
    // Busy while the daemon waits synchronously (no client timeout).
    expect(store.isActionRunning('web', 'poke')).toBe(true)
    expect(store.runningActionList).toEqual([{ program: 'web', action: 'poke' }])
    const outcome = await pending
    expect(outcome).toMatchObject({
      program: 'web',
      action: 'poke',
      status: 'ok',
      exitCode: 0,
      durationMs: 12,
      output: 'hello\n',
      error: null,
    })
    expect(store.isActionRunning('web', 'poke')).toBe(false)
    expect(store.runningActionList).toEqual([])
    expect(store.actionOutcomes).toHaveLength(1)
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('/api/programs/web/actions/poke')
    expect(init.method).toBe('POST')
    store.stop()
  })

  it('runAction() records a non-zero exit as failed and a timeout as timeout', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('web')]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({ ok: true, json: async () => actionBody({ exit_code: 3 }) })
      .mockResolvedValueOnce({
        ok: true,
        json: async () => actionBody({ exit_code: null, timed_out: true, output: '…' }),
      })
    vi.stubGlobal('fetch', fetchMock)

    expect((await store.runAction('web', 'poke'))?.status).toBe('failed')
    expect((await store.runAction('web', 'poke'))?.status).toBe('timeout')
    expect(store.actionOutcomes.map((o) => o.status)).toEqual(['failed', 'timeout'])
    store.stop()
  })

  it('runAction() turns a 409 into one line, not a result card', async () => {
    const { store } = openStore()
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: false,
        status: 409,
        json: async () => ({ error: 'action web.poke is already running' }),
      }),
    )

    const outcome = await store.runAction('web', 'poke')
    expect(outcome).toBeNull()
    expect(store.actionOutcomes).toHaveLength(0)
    expect(store.actionHint).toContain('已在运行')
    expect(store.isActionRunning('web', 'poke')).toBe(false)
    store.dismissActionHint()
    expect(store.actionHint).toBeNull()
    store.stop()
  })

  it('runAction() records unknown program/action and network failures with a reason', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('web')]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({ ok: false, status: 404, json: async () => ({ error: 'unknown program "web"' }) })
      .mockRejectedValueOnce(new Error('connection refused'))
    vi.stubGlobal('fetch', fetchMock)

    const notFound = await store.runAction('web', 'ghost')
    expect(notFound?.status).toBe('error')
    expect(notFound?.error).toContain('unknown program')
    const offline = await store.runAction('web', 'poke')
    expect(offline?.status).toBe('error')
    expect(offline?.error).toContain('connection refused')
    expect(store.actionOutcomes).toHaveLength(2)
    store.stop()
  })

  it('runAction() refuses a second trigger while the same action runs', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('web')]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    let resolveFetch!: (v: unknown) => void
    const fetchMock = vi.fn().mockImplementation(
      () => new Promise((r) => {
        resolveFetch = r
      }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const first = store.runAction('web', 'poke')
    const second = await store.runAction('web', 'poke')
    expect(second).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(store.actionHint).toContain('已在运行')
    resolveFetch({ ok: true, json: async () => actionBody() })
    await first
    expect(store.actionOutcomes).toHaveLength(1)
    store.stop()
  })

  it('dismissActionOutcome() closes one card at a time', async () => {
    const { store } = openStore()
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ ok: true, json: async () => actionBody() }),
    )
    await store.runAction('web', 'poke')
    await store.runAction('web', 'poke')
    const [a, b] = store.actionOutcomes
    store.dismissActionOutcome(a!.id)
    expect(store.actionOutcomes.map((o) => o.id)).toEqual([b!.id])
    store.clearActionOutcomes()
    expect(store.actionOutcomes).toHaveLength(0)
    store.stop()
  })

  // -- webui-overview-redesign 3.4: metrics history cache -------------------

  /** A metrics frame body: one program ('web') plus the system series. */
  function metricsDoc(seq: number, ts: number[]): MetricsHistoryDoc {
    const series: ProgramSeries = {
      name: 'web',
      ts,
      cpu: ts.map((_, i) => (i === 0 ? null : 1.5)),
      mem: ts.map(() => 2048),
      log_ts: ts,
      out: ts.map(() => 3),
      err: ts.map(() => 0),
    }
    return {
      seq,
      step_ms: 1000,
      system: {
        ts,
        cpu: ts.map(() => 1),
        mem_used: ts.map(() => 2),
        mem_total: ts.map(() => 3),
      },
      programs: [series],
    }
  }

  it('replaces on a history frame and appends sample points, bounded to 300', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.METRICS_HISTORY, encode(metricsDoc(1, [1_000, 2_000]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metrics!.seq).toBe(1)
    expect(store.metricsFor('web')!.ts).toEqual([1_000, 2_000])
    expect(store.metricsFor('web')!.cpu).toEqual([null, 1.5])
    expect(store.metrics!.system.ts).toEqual([1_000, 2_000])

    // A SAMPLE frame appends its single point to every series.
    ws.serverFrame(frameFor(MSG.METRICS_SAMPLE, encode(metricsDoc(2, [3_000]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')!.ts).toEqual([1_000, 2_000, 3_000])
    expect(store.metricsFor('web')!.log_ts).toEqual([1_000, 2_000, 3_000])
    expect(store.metrics!.system.ts).toEqual([1_000, 2_000, 3_000])
    expect(store.metrics!.seq).toBe(2)

    // A racing tick (timestamp already cached) never duplicates a point.
    ws.serverFrame(frameFor(MSG.METRICS_SAMPLE, encode(metricsDoc(2, [3_000]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')!.ts).toEqual([1_000, 2_000, 3_000])

    // A new HISTORY frame replaces the window wholesale (reconnect resync).
    ws.serverFrame(frameFor(MSG.METRICS_HISTORY, encode(metricsDoc(4, [9_000]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')!.ts).toEqual([9_000])

    // Bounded: 320 points keep only the newest 300.
    const many = Array.from({ length: 320 }, (_, i) => 10_000 + i)
    ws.serverFrame(frameFor(MSG.METRICS_HISTORY, encode(metricsDoc(5, many) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')!.ts).toHaveLength(300)
    expect(store.metricsFor('web')!.ts[0]).toBe(10_020)
    store.stop()
  })

  it('drops the series of a program removed through a STATUS delta', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('web')]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    ws.serverFrame(frameFor(MSG.METRICS_HISTORY, encode(metricsDoc(1, [1_000]) as never)))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')).not.toBeNull()

    const payload = JSON.stringify({ programs: [], removed: ['web'] })
    ws.serverFrame(frameFor(MSG.STATUS, new TextEncoder().encode(payload) as never))
    await new Promise((r) => setTimeout(r, 0))
    expect(store.metricsFor('web')).toBeNull()
    store.stop()
  })

  it('refetches the whole history per poll tick when the socket is down', async () => {
    vi.useFakeTimers()
    const fetchMock = vi.fn().mockImplementation((url: string) =>
      Promise.resolve({
        ok: true,
        json: async () => (url === '/api/overview' ? doc([prog('a')]) : metricsDoc(7, [1_000])),
      }),
    )
    vi.stubGlobal('fetch', fetchMock)
    const { store, ws } = openStore()
    ws.serverFrame(frameFor(MSG.SNAPSHOT, encode(doc([prog('a')]) as never)))
    await vi.advanceTimersByTimeAsync(1)
    ws.serverClose()
    await vi.advanceTimersByTimeAsync(1)
    expect(store.getSnapshot().transport).toBe('poll')
    await vi.advanceTimersByTimeAsync(3000)
    expect(fetchMock).toHaveBeenCalledWith('/api/metrics/history', {
      credentials: 'same-origin',
    })
    expect(store.metricsFor('web')!.ts).toEqual([1_000])
    // A non-history answer (no seq) is never cached.
    expect(store.metricsFor('a')).toBeNull()
    store.stop()
    vi.useRealTimers()
  })

  it('removeProgram() posts to the standalone removal endpoint and drops the row', async () => {
    const { store, ws } = openStore()
    ws.serverFrame(
      frameFor(
        MSG.SNAPSHOT,
        encode(
          doc([prog('npx', { app: '', standalone: true }), prog('web')]) as never,
        ),
      ),
    )
    await new Promise((r) => setTimeout(r, 0))
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({
        app: 'npx',
        standalone: true,
        config_path: '/t/adhoc/npx.toml',
        deleted_file: true,
        kept_config: null,
        already_unregistered: false,
        programs: ['npx'],
        applied: true,
        result: 'standalone program npx removed; no apply needed',
      }),
    })
    vi.stubGlobal('fetch', fetchMock)
    const result = await store.removeProgram('npx')
    expect(result.standalone).toBe(true)
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('/api/programs/npx/remove')
    expect(init.method).toBe('POST')
    // A 2xx answer is authoritative: the record left the projection.
    expect(store.getSnapshot().doc!.programs.map((p) => p.name)).toEqual(['web'])
    store.stop()
  })
})
