// @vitest-environment happy-dom
//
// refine-webui-visual-actions 4.4: the process detail page's resident
// "自定义动作" section, its shared confirm step and the readable "上次退出"
// notice. Also covers the busy state of the action buttons (4.3).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import '../views/program-detail.js'
import type { AkProgramDetail } from '../views/program-detail.js'
import type { AkActionMenu } from '../components/action-menu.js'
import type { AkRateBars } from '../components/rate-bars.js'
import type { ConsoleStore } from '../lib/store.js'
import type { ProgramActionInfo, ProgramInfo, ProgramSeries, StatusDoc } from '../lib/types.js'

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
      log_buffer_bytes: 2 * 1024 * 1024,
    },
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
    programs: [p],
  }
}

/**
 * Store stub: the detail page reads the snapshot, the running states and the
 * retained metrics series (`null` = no history, the placeholder case).
 */
function stubStore(
  p: ProgramInfo,
  running: (action: string) => boolean = () => false,
  series: ProgramSeries | null = null,
  mode: 'daemon' | 'dev' = 'daemon',
) {
  const runAction = vi.fn().mockResolvedValue(null)
  const store = {
    getSnapshot: () => ({ doc: doc(p), transport: 'live' as const, mode }),
    subscribe: () => () => {},
    start: () => {},
    isActionRunning: (_program: string, action: string) => running(action),
    runAction,
    metricsFor: () => series,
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
    series?: ProgramSeries | null,
  ): Promise<{ el: AkProgramDetail; runAction: ReturnType<typeof vi.fn> }> {
    const { store, runAction } = stubStore(p, running, series)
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
    const confirm = menu.overlayRoot.querySelector<HTMLButtonElement>('.confirm-action')!
    expect(confirm.dataset.kind).toBe('action')
    expect(menu.overlayRoot.textContent).toContain('web.rebuild')
    expect(menu.overlayRoot.textContent).toContain('make -j4')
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

  // -- fix-webui-detail-and-bar-layout 1.1/1.2 -----------------------------

  it('keeps every non-log block at its content height (webui-ui: 指标条不被压缩)', async () => {
    const { el } = await mount(program())
    const css = (el.constructor as typeof AkProgramDetail).styles.cssText as string
    // Every direct child except the log viewer exits the shrink pool. Without
    // this the metrics strip (`overflow: hidden` → automatic minimum size 0)
    // is the only block that can be squeezed, and its rows get clipped.
    expect(css).toMatch(/:host > \*:not\(ak-log-viewer\)\s*\{[^}]*flex:\s*0 0 auto/)
    // The log viewer then owns the remaining height, spelled with `:host >`
    // so it out-ranks the (0,1,0) universal selector — otherwise it grows to
    // its content height instead of filling the rest of the page (design D1).
    expect(css).toMatch(/:host > ak-log-viewer\s*\{[^}]*flex:\s*1 1 0/)
    expect(css).toMatch(/:host > ak-log-viewer\s*\{[^}]*min-height:\s*260px/)
  })

  it('labels a standalone record\'s app segment instead of a `-` placeholder (webui-ui: 散装程序标题行不出现占位符)', async () => {
    const standalone = await mount(program({ app: '', name: 'adhoc-one' }))
    const crumb = standalone.el.shadowRoot!.querySelector('.crumb')!
    expect(crumb.textContent).toBe('散装程序')
    expect(crumb.textContent).not.toBe('-')
    expect(standalone.el.shadowRoot!.querySelector('header')!.textContent).not.toMatch(
      /(^|[\s/])-(?=$|[\s/])/,
    )

    // App-internal programs keep the breadcrumb link unchanged.
    document.body.innerHTML = ''
    const internal = await mount(program({ app: 'demo', name: 'web' }))
    const link = internal.el.shadowRoot!.querySelector('.crumb')!
    expect(link.tagName.toLowerCase()).toBe('a')
    expect(link.textContent).toBe('demo')
  })

  it('renders the log viewer in dev mode too, without the old placeholder note (dev-webui-program-logs 5.1)', async () => {
    const { store } = stubStore(program(), () => false, null, 'dev')
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = store
    el.app = 'demo'
    el.program = 'web'
    document.body.appendChild(el)
    await el.updateComplete
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete

    const viewer = el.shadowRoot!.querySelector('ak-log-viewer')!
    expect(viewer).not.toBeNull()
    expect((viewer as unknown as { program: string }).program).toBe('web')
    expect(el.shadowRoot!.querySelector('.log-note')).toBeNull()
    expect(el.shadowRoot!.textContent).not.toContain('dev 模式不采集程序输出')

    // The daemon-mode rendering stays identical.
    document.body.innerHTML = ''
    const daemon = await mount(program())
    expect(daemon.el.shadowRoot!.querySelector('ak-log-viewer')).not.toBeNull()
    expect(daemon.el.shadowRoot!.querySelector('.log-note')).toBeNull()
  })
})

// -- webui-navigation-density-and-theme 5.4: no native dialogs --------------

describe('standalone program removal confirmation (design D5)', () => {
  afterEach(() => {
    document.body.innerHTML = ''
    vi.restoreAllMocks()
    history.replaceState({}, '', '/')
  })

  it('confirms through the shared layer and never raises a native dialog', async () => {
    const p = program({ app: '', name: 'serve', standalone: true })
    const removeProgram = vi
      .fn()
      .mockResolvedValue({ result: 'program[serve] removed; no apply needed' })
    const setFlash = vi.fn()
    const store = {
      getSnapshot: () => ({ doc: doc(p), transport: 'live' as const }),
      subscribe: () => () => {},
      start: () => {},
      isActionRunning: () => false,
      runAction: vi.fn().mockResolvedValue(null),
      removeProgram,
      setFlash,
    } as unknown as ConsoleStore
    const nativeConfirm = vi.fn()
    vi.stubGlobal('confirm', nativeConfirm)
    history.replaceState({}, '', '/program/serve')

    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = store
    el.app = ''
    el.program = 'serve'
    document.body.appendChild(el)
    await el.updateComplete
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete

    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('button[data-kind="remove"]')!
    expect(trigger.textContent).toContain('移除程序')
    trigger.click()
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete

    // The console's own layer names the record and the deletion boundary;
    // nothing is sent before the confirm button.
    const layer = el.shadowRoot!.querySelector('ak-confirm') as unknown as {
      shadowRoot: ShadowRoot
    }
    const text = layer.shadowRoot.textContent!
    expect(text).toContain('移除散装程序「serve」')
    expect(text).toContain('app_dir/adhoc/serve.toml')
    expect(text).toContain('不会自动停止')
    expect(nativeConfirm).not.toHaveBeenCalled()
    expect(removeProgram).not.toHaveBeenCalled()

    layer.shadowRoot.querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await new Promise((r) => setTimeout(r, 0))

    expect(removeProgram).toHaveBeenCalledTimes(1)
    expect(removeProgram).toHaveBeenCalledWith('serve')
    expect(setFlash).toHaveBeenCalledWith('program[serve] removed; no apply needed', true)
    expect(nativeConfirm).not.toHaveBeenCalled()
    expect(location.pathname).toBe('/')
  })
})

// -- webui-overview-redesign 4.2: the metrics panel -------------------------

describe('ak-program-detail metrics panel (webui-overview-redesign 4.2)', () => {
  afterEach(() => {
    document.body.innerHTML = ''
    vi.restoreAllMocks()
    localStorage.clear()
  })

  function series(): ProgramSeries {
    return {
      name: 'web',
      ts: [1_000, 2_000, 3_000],
      cpu: [1, null, 3],
      mem: [10, null, 30],
      log_ts: [2_000, 3_000],
      out: [4, 5],
      err: [0, 2],
    }
  }

  async function mountDetail(s: ProgramSeries | null): Promise<AkProgramDetail> {
    const { store } = stubStore(program(), () => false, s)
    const el = document.createElement('ak-program-detail') as AkProgramDetail
    el.store = store
    el.app = 'demo'
    el.program = 'web'
    document.body.appendChild(el)
    await el.updateComplete
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    return el
  }

  function cells(el: AkProgramDetail): HTMLLIElement[] {
    return [...el.shadowRoot!.querySelectorAll<HTMLLIElement>('.metrics > li')]
  }

  it('holds the four facts plus the three trend cells (指标面板含走势)', async () => {
    const el = await mountDetail(series())
    const list = cells(el)
    expect(list).toHaveLength(7)
    expect(list.slice(0, 4).map((c) => c.querySelector('.k')!.textContent)).toEqual([
      'PID',
      '运行时长',
      '退出 / 重启',
      '健康',
    ])
    expect(list.slice(4).map((c) => c.getAttribute('data-metric'))).toEqual(['cpu', 'mem', 'log'])
    for (const cell of list.slice(4)) {
      // Every trend cell renders the last five minutes' line (decorative svg).
      expect(cell.querySelector('ak-sparkline')).not.toBeNull()
    }
    // The log-rate cell also carries the four-window comparison
    // (webui-ui: 详情页四窗口对比).
    const bars = list[6]!.querySelector('ak-rate-bars') as AkRateBars
    expect(bars).not.toBeNull()
    await bars.updateComplete
    expect(
      [...bars.shadowRoot!.querySelectorAll('.window')].map((w) => w.getAttribute('data-window')),
    ).toEqual(['1s', '10s', '1m', '5m'])
  })

  it('feeds each sparkline from the retained series and shows both rate streams', async () => {
    const el = await mountDetail(series())
    const list = cells(el)
    const cpu = list[4]!.querySelector('ak-sparkline')!
    const mem = list[5]!.querySelector('ak-sparkline')!
    const log = list[6]!.querySelector('ak-sparkline')!
    expect(cpu.getAttribute('data-empty')).toBe('false')
    expect(cpu.getAttribute('data-points')).toBe('3')
    // The log series has its own timestamps (a restart clears it).
    expect(log.getAttribute('data-span-ms')).toBe('1000')
    expect(mem.getAttribute('data-empty')).toBe('false')
    const rate = list[6]!.querySelector('.rate-values')!
    expect(rate.textContent).toContain('输出')
    expect(rate.textContent).toContain('错误')
  })

  it('shows the trend placeholder when the program has no samples (无历史显示占位)', async () => {
    const el = await mountDetail(null)
    const sparks = [...el.shadowRoot!.querySelectorAll('.metrics ak-sparkline')]
    expect(sparks).toHaveLength(3)
    for (const spark of sparks) {
      expect(spark.getAttribute('data-empty')).toBe('true')
      // No fabricated zero line.
      expect(spark.shadowRoot!.querySelector('path.line')).toBeNull()
    }
  })
})
