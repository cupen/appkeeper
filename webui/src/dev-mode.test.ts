// @vitest-environment happy-dom
//
// add-dev-webui 7.1/7.2: the console converges its entry points on the host
// reported by `GET /api/mode`. `dev` hides registry-only entries (app/standalone
// removal, pending/apply) while keeping lifecycle controls, custom actions and
// the log viewer (dev-webui-program-logs 5.1); `daemon` and a failed probe keep
// the full console.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { AkAppOverview } from './views/app-overview.js'
import { AkProgramDetail } from './views/program-detail.js'
import type { AkOverviewBar } from './components/overview-bar.js'
import { AkApp } from './app-shell.js'
import type { AkCredentialGate } from './components/credential-gate.js'
import { consoleStore, type ConsoleStore } from './lib/store.js'
import {
  STORED_TOKEN_KEY,
  cancelCredential,
  resetAuth,
  shouldPrompt,
  withSession,
} from './lib/credentials.js'
import { resetBootstrap } from './lib/bootstrap.js'
import type { ConsoleMode, ProgramInfo, StatusDoc } from './lib/types.js'

// Side-effect imports register the custom elements (type-only class imports
// are elided by the TS transform).
import './views/app-overview.js'
import './views/program-detail.js'
import './components/overview-bar.js'
import './app-shell.js'
import './components/credential-gate.js'

function program(overrides: Partial<ProgramInfo> = {}): ProgramInfo {
  return {
    app: 'demo',
    name: 'web',
    state: 'running',
    pid: 42,
    unhealthy: false,
    uptime_secs: 65,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    actions: [{ name: 'rebuild', command: 'make -j4', timeout: 120 }],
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
    ...overrides,
  }
}

function doc(programs: ProgramInfo[], pending: StatusDoc['pending'] = emptyPending()): StatusDoc {
  return {
    daemon: {
      version: '0.1.0',
      build: {
        git_commit: '02d37e02dec',
        built_at: '2026-01-01T00:00:00Z',
        target: 'x86_64-unknown-linux-gnu',
        rustc: 'rustc 1.90.0 (0000000 2026-01-01)',
      },
      socket: '/tmp/ak.sock',
      port: 9877,
      apps: 1,
      system: { cpu_percent: 1, mem_used_bytes: 1, mem_total_bytes: 2 },
      monitor_interval: 1,
      uptime_secs: 90,
      config_source: '/tmp/appkeeper.toml',
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    pending,
    programs,
  }
}

function emptyPending(): StatusDoc['pending'] {
  return { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] }
}

/** Minimal store stub: fixed snapshot + the methods a view may read. */
function stubStore(d: StatusDoc, mode: ConsoleMode): ConsoleStore {
  return {
    getSnapshot: () => ({ doc: d, transport: 'live' as const, mode }),
    subscribe: () => () => {},
    start: () => {},
    isActionRunning: () => false,
    runAction: vi.fn().mockResolvedValue(null),
    programAction: vi.fn(),
    removeProgram: vi.fn(),
    removeApp: vi.fn(),
    apply: vi.fn(),
    flash: null,
    setFlash: vi.fn(),
    clearFlash: vi.fn(),
  } as unknown as ConsoleStore
}

async function settle(el: { updateComplete?: Promise<unknown> }): Promise<void> {
  await new Promise((r) => setTimeout(r, 0))
  await el.updateComplete
}

afterEach(() => {
  document.body.innerHTML = ''
  localStorage.clear()
  resetAuth()
  resetBootstrap()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('credential gate host hint (7.2)', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
    localStorage.clear()
    resetAuth()
    resetBootstrap()
  })

  it('dev mode points at the ak dev terminal, never ak webui', async () => {
    localStorage.setItem(STORED_TOKEN_KEY, 'stale-tok')
    vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 401 })))
    const gate = document.createElement('ak-credential-gate') as AkCredentialGate
    ;(gate as unknown as { store: ConsoleStore }).store = {
      consoleMode: 'dev',
      subscribe: () => () => {},
    } as unknown as ConsoleStore
    document.body.appendChild(gate)

    const pending = withSession(async () => new Response('{}', { status: 401 }))
    for (let i = 0; i < 100 && !shouldPrompt(); i++) await new Promise((r) => setTimeout(r, 0))
    await gate.updateComplete

    const text = (gate.shadowRoot?.textContent ?? '').replace(/\s+/g, ' ')
    expect(text).toContain('token 已失效')
    expect(text).toContain('ak dev')
    expect(text).not.toContain('ak webui')
    cancelCredential()
    await pending
  })
})

describe('program detail host convergence (7.2)', () => {
  it('dev keeps lifecycle/custom actions and the log viewer without a placeholder note', async () => {
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = stubStore(doc([program()]), 'dev')
    el.app = 'demo'
    el.program = 'web'
    document.body.appendChild(el)
    await settle(el)

    // Custom actions and the ⋯ lifecycle menu stay available.
    expect(el.shadowRoot!.querySelector('.actions')).not.toBeNull()
    expect(el.shadowRoot!.querySelector('.op-trigger')).not.toBeNull()
    // The dev host captures output in memory: same log viewer as daemon, no
    // explanation placeholder.
    expect(el.shadowRoot!.querySelector('ak-log-viewer')).not.toBeNull()
    expect(el.shadowRoot!.querySelector('.log-note')).toBeNull()
    expect(el.shadowRoot!.textContent).not.toContain('dev 模式不采集程序输出')
  })

  it('dev hides the standalone removal entry', async () => {
    const p = program({ app: '', name: 'serve', standalone: true, actions: [] })
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = stubStore(doc([p]), 'dev')
    el.app = ''
    el.program = 'serve'
    document.body.appendChild(el)
    await settle(el)
    expect(el.shadowRoot!.querySelector('button[data-kind="remove"]')).toBeNull()
  })

  it('daemon still renders the log viewer', async () => {
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = stubStore(doc([program()]), 'daemon')
    el.app = 'demo'
    el.program = 'web'
    document.body.appendChild(el)
    await settle(el)
    expect(el.shadowRoot!.querySelector('ak-log-viewer')).not.toBeNull()
    expect(el.shadowRoot!.querySelector('.log-note')).toBeNull()
    expect(el.shadowRoot!.textContent).not.toContain('dev 模式不采集程序输出')
  })
})

describe('app overview host convergence (7.2)', () => {
  it('dev hides removal and pending/apply while keeping row quick actions', async () => {
    const pending: StatusDoc['pending'] = {
      programs: [{ app: 'demo', program: 'web', running: true }],
      apps_added: [],
      apps_removed: [],
      daemon_hints: [],
      errors: [],
    }
    const view = document.createElement('ak-app-overview') as AkAppOverview
    view.store = stubStore(doc([program()], pending), 'dev')
    view.app = 'demo'
    document.body.appendChild(view)
    await settle(view)

    expect(view.shadowRoot!.querySelector('button[data-kind="remove"]')).toBeNull()
    expect(view.shadowRoot!.querySelector('.apply-strip')).toBeNull()
    expect(view.shadowRoot!.textContent).not.toContain('待应用变更')
    // Row-level lifecycle control is a control, not a registry entry.
    expect(view.shadowRoot!.querySelector('ak-program-table')!.shadowRoot!
      .querySelector('.op-trigger')).not.toBeNull()
  })

  it('daemon keeps removal and apply', async () => {
    const pending: StatusDoc['pending'] = {
      programs: [{ app: 'demo', program: 'web', running: true }],
      apps_added: [],
      apps_removed: [],
      daemon_hints: [],
      errors: [],
    }
    const view = document.createElement('ak-app-overview') as AkAppOverview
    view.store = stubStore(doc([program()], pending), 'daemon')
    view.app = 'demo'
    document.body.appendChild(view)
    await settle(view)

    expect(view.shadowRoot!.querySelector('button[data-kind="remove"]')).not.toBeNull()
    expect(view.shadowRoot!.querySelector('.apply-strip')).not.toBeNull()
  })
})

describe('overview bar host convergence (7.2)', () => {
  it('dev hides the pending/apply strip', async () => {
    const pending: StatusDoc['pending'] = {
      programs: [{ app: 'demo', program: 'web', running: true }],
      apps_added: [],
      apps_removed: [],
      daemon_hints: [],
      errors: [],
    }
    const bar = document.createElement('ak-overview-bar') as AkOverviewBar
    bar.store = stubStore(doc([program()], pending), 'dev')
    document.body.appendChild(bar)
    await settle(bar)
    expect(bar.shadowRoot!.querySelector('.pending')).toBeNull()
  })
})

describe('shell DEV badge (7.2)', () => {
  class FakeWebSocket {
    static OPEN = 1
    static instances: FakeWebSocket[] = []
    readyState = 0
    onopen: (() => void) | null = null
    onclose: (() => void) | null = null
    onerror: (() => void) | null = null
    onmessage: ((ev: { data: ArrayBuffer }) => void) | null = null
    constructor(public url: string) {
      FakeWebSocket.instances.push(this)
    }
    send(): void {}
    close(): void {}
  }

  it('shows DEV only when /api/mode reports dev', async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ mode: 'dev' }), { status: 200 })),
    )
    history.replaceState({}, '', '/')

    const shell = document.createElement('ak-app') as AkApp
    document.body.appendChild(shell)
    await settle(shell)
    // The probe resolves asynchronously; give the store one more turn.
    await new Promise((r) => setTimeout(r, 0))
    await shell.updateComplete

    const badge = shell.shadowRoot!.querySelector('.mode-badge')
    expect(badge).not.toBeNull()
    expect(badge!.textContent).toContain('DEV')
    consoleStore.stop()
  })
})
