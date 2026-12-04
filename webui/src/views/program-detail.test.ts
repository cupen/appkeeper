// @vitest-environment happy-dom
//
// refine-webui-visual-actions 4.4: the process detail page's resident
// "自定义动作" section, its shared confirm step and the readable "上次退出"
// notice. Also covers the busy state of the action buttons (4.3).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import '../views/program-detail.js'
import type { AkProgramDetail } from '../views/program-detail.js'
import type { AkActionMenu } from '../components/action-menu.js'
import type { ConsoleStore } from '../lib/store.js'
import type { ProgramActionInfo, ProgramInfo, StatusDoc } from '../lib/types.js'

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
    last_exit_code: null,
    last_exit_signal: null,
    actions: [],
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

function doc(p: ProgramInfo): StatusDoc {
  return {
    daemon: {
      version: '0.1.0',
      build: {
        git_commit: '02d37e02dedc',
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
    },
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
    programs: [p],
  }
}

/** Store stub: the detail page only reads the snapshot + running states. */
function stubStore(p: ProgramInfo, running: (action: string) => boolean = () => false) {
  const runAction = vi.fn().mockResolvedValue(null)
  const store = {
    getSnapshot: () => ({ doc: doc(p), transport: 'live' as const }),
    subscribe: () => () => {},
    start: () => {},
    isActionRunning: (_program: string, action: string) => running(action),
    runAction,
  } as unknown as ConsoleStore
  return { store, runAction }
}

const rebuild: ProgramActionInfo = { name: 'rebuild', command: 'make -j4', timeout: 120 }
const migrate: ProgramActionInfo = { name: 'migrate', command: 'db migrate', timeout: 30 }

describe('ak-program-detail custom actions', () => {
  beforeEach(() => {
    localStorage.clear()
  })

  afterEach(() => {
    document.body.innerHTML = ''
    vi.restoreAllMocks()
  })

  async function mount(
    p: ProgramInfo,
    running?: (action: string) => boolean,
  ): Promise<{ el: AkProgramDetail; runAction: ReturnType<typeof vi.fn> }> {
    const { store, runAction } = stubStore(p, running)
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = store
    el.app = p.app
    el.program = p.name
    document.body.appendChild(el)
    await el.updateComplete
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    return { el, runAction }
  }

  it('lists name, command and timeout between the command block and the log viewer', async () => {
    const { el } = await mount(program({ actions: [migrate, rebuild] }))
    const section = el.shadowRoot!.querySelector('.actions')!
    expect(section).not.toBeNull()
    const text = section.textContent!
    expect(text).toContain('rebuild')
    expect(text).toContain('make -j4')
    expect(text).toContain('超时 120s')
    expect(text).toContain('migrate')
    expect(text).toContain('db migrate')
    // Rows follow the projection order (the daemon sorts, the view must not).
    const rows = [...section.querySelectorAll('.action-run')].map((n) =>
      n.getAttribute('data-action'),
    )
    expect(rows).toEqual(['migrate', 'rebuild'])

    // Information flow: command → actions → log viewer (remaining height).
    const order = [...el.shadowRoot!.querySelectorAll('.command, .actions, ak-log-viewer')].map(
      (n) => n.className || n.tagName.toLowerCase(),
    )
    expect(order).toEqual(['command', 'actions', 'ak-log-viewer'])
  })

  it('renders no section when the program declares no actions', async () => {
    const { el } = await mount(program({ actions: [] }))
    expect(el.shadowRoot!.querySelector('.actions')).toBeNull()
    const order = [...el.shadowRoot!.querySelectorAll('.command, .actions, ak-log-viewer')].map(
      (n) => n.className || n.tagName.toLowerCase(),
    )
    expect(order).toEqual(['command', 'ak-log-viewer'])
  })

  it('clicking a row opens the shared confirm step; only confirm requests', async () => {
    const { el, runAction } = await mount(program({ actions: [rebuild] }))
    el.shadowRoot!.querySelector<HTMLButtonElement>('.action-run[data-action="rebuild"]')!.click()
    await el.updateComplete

    const menu = el.shadowRoot!.querySelector('ak-action-menu') as AkActionMenu
    const confirm = menu.shadowRoot!.querySelector<HTMLButtonElement>('.confirm-action')!
    expect(confirm.dataset.kind).toBe('action')
    expect(menu.shadowRoot!.textContent).toContain('web.rebuild')
    expect(menu.shadowRoot!.textContent).toContain('make -j4')
    expect(runAction).not.toHaveBeenCalled()

    confirm.click()
    await el.updateComplete
    expect(runAction).toHaveBeenCalledTimes(1)
    expect(runAction).toHaveBeenCalledWith('web', 'rebuild')
  })

  it('shows a running action as busy and disabled', async () => {
    const { el } = await mount(program({ actions: [rebuild] }), (a) => a === 'rebuild')
    const button = el.shadowRoot!.querySelector<HTMLButtonElement>('.action-run[data-action="rebuild"]')!
    expect(button.disabled).toBe(true)
    expect(button.textContent).toContain('执行中…')
  })

  it('renders the last exit as readable text (code and signal), never the raw string', async () => {
    const exitCode = program({
      state: 'exited',
      last_exit: 'exit status: 0 after 4.5s',
      last_exit_code: 0,
      last_exit_duration_secs: 4.5,
    })
    const byCode = await mount(exitCode)
    const codeNotice = byCode.el.shadowRoot!.querySelector('.notice[data-tone="info"]')!
    expect(codeNotice.textContent).toBe('上次退出：退出码 0（运行 4.5s）')
    expect(byCode.el.shadowRoot!.textContent).not.toContain('exit status')

    document.body.innerHTML = ''
    const bySignal = await mount(
      program({
        state: 'exited',
        last_exit: 'signal: 9 (SIGKILL) after 2.0s',
        last_exit_signal: 9,
        last_exit_duration_secs: 2.0,
      }),
    )
    const signalNotice = bySignal.el.shadowRoot!.querySelector('.notice[data-tone="info"]')!
    expect(signalNotice.textContent).toContain('终止信号 9（SIGKILL）')
    expect(signalNotice.textContent).toContain('运行 2.0s')

    // A failed start shows the daemon's reason verbatim (no stale exit code).
    document.body.innerHTML = ''
    const byFailure = await mount(
      program({
        state: 'fatal',
        last_exit: 'spawn error: no such file or directory',
        last_exit_error: 'spawn error: no such file or directory',
      }),
    )
    const failureNotice = byFailure.el.shadowRoot!.querySelector('.notice[data-tone="info"]')!
    expect(failureNotice.textContent).toBe('上次退出：spawn error: no such file or directory')
  })
})
