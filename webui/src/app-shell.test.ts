// @vitest-environment happy-dom
/**
 * Shell audit: the console frame — brand sidebar + console tree + routed
 * outlet. Routes: `/` (dashboard), `/app/:app` (app overview), and
 * `/app/:app/program/:program` (detail). Unknown paths fall back to the
 * dashboard.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { matchRoute, navigate } from './router.js'
import { AkApp, ROUTES } from './app-shell.js'
import { consoleStore } from './lib/store.js'
import { STORED_TOKEN_KEY, resetAuth } from './lib/credentials.js'
import { resetBootstrap } from './lib/bootstrap.js'
import { MSG, type ProgramInfo, type StatusDoc } from './lib/types.js'
import { applyThemeMode } from './theme.js'
import { encode } from '@msgpack/msgpack'

describe('shell route surface', () => {
  it('ships the console routes (dashboard, app, program, standalone)', () => {
    expect(ROUTES).toEqual([
      { id: 'dashboard', pattern: '/' },
      { id: 'app', pattern: '/app/:app' },
      { id: 'program', pattern: '/app/:app/program/:program' },
      { id: 'standalone', pattern: '/program/:program' },
    ])
  })

  it('resolves `/` and falls back for anything else', () => {
    expect(matchRoute(ROUTES, '/')?.id).toBe('dashboard')
    expect(matchRoute(ROUTES, '/sessions')).toBeNull()
  })

  it('resolves app and program deep links with encoded params', () => {
    const app = matchRoute(ROUTES, '/app/demo-app')
    expect(app?.id).toBe('app')
    expect(app?.params['app']).toBe('demo-app')
    const prog = matchRoute(ROUTES, '/app/my%20app/program/worker%201')
    expect(prog?.id).toBe('program')
    expect(prog?.params['app']).toBe('my%20app')
    expect(prog?.params['program']).toBe('worker%201')
  })

  it('resolves an app-less standalone detail deep link', () => {
    const standalone = matchRoute(ROUTES, '/program/npx%20serve')
    expect(standalone?.id).toBe('standalone')
    expect(standalone?.params['program']).toBe('npx%20serve')
  })
})

// -- guard-remove-until-stopped 4.3: sidebar/overview convergence -----------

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

function program(app: string, name: string): ProgramInfo {
  return {
    app,
    name,
    state: 'stopped',
    pid: null,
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

function snapshotFrame(doc: StatusDoc): Uint8Array {
  const payload = encode(doc)
  const out = new Uint8Array(payload.length + 1)
  out[0] = MSG.SNAPSHOT
  out.set(payload, 1)
  return out
}

function statusFrame(body: unknown): Uint8Array {
  const text = new TextEncoder().encode(JSON.stringify(body))
  const out = new Uint8Array(text.length + 1)
  out[0] = MSG.STATUS
  out.set(text, 1)
  return out
}

function doc(programs: ProgramInfo[]): StatusDoc {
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
      log_buffer_lines: 1000,
    },
    pending: { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] },
    programs,
  }
}

const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

// -- show-build-version 3.1/3.3: version slot + about dialog ----------------

describe('brand version slot and about dialog (show-build-version 3.1/3.3)', () => {
  beforeEach(() => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    // Fully offline: no REST fallback may inject a projection behind the
    // assertions (the shared store keeps the last doc across tests).
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/')
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mount(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function versionButton(el: AkApp): HTMLButtonElement {
    return el.shadowRoot!.querySelector<HTMLButtonElement>('.version')!
  }

  function dialog(el: AkApp): HTMLElement | null {
    return el.shadowRoot!.querySelector('ak-version-dialog')
  }

  it('keeps the brand mark and shows a version placeholder with no projection', async () => {
    const shell = await mount()
    const mark = shell.shadowRoot!.querySelector('.brand .mark')
    expect(mark?.textContent?.trim()).toBe('ak')
    expect(shell.shadowRoot!.querySelector('.brand .name')?.textContent?.trim()).toBe('appkeeper')
    // The version button sits outside the anchor: a click cannot navigate.
    expect(shell.shadowRoot!.querySelector('.brand .version')).toBeNull()
    const button = versionButton(shell)
    expect(button.textContent?.trim()).toBe('v—')
    expect(button.getAttribute('aria-haspopup')).toBe('dialog')
    expect(button.getAttribute('title')).toContain('双击查看版本详情')
    expect(button.getAttribute('aria-label')).toContain('双击查看版本详情')
    button.click()
    expect(location.pathname).toBe('/')
    shell.remove()
  })

  it('opens the dialog on double-click (offline: only the notice) and closes on Esc', async () => {
    const shell = await mount()
    const button = versionButton(shell)
    expect(dialog(shell)).toBeNull()

    button.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, composed: true }))
    await tick()
    await shell.updateComplete

    const host = dialog(shell) as unknown as { shadowRoot: ShadowRoot }
    expect(host).not.toBeNull()
    expect(host.shadowRoot.textContent).toContain('当前未连接守护进程')

    host.shadowRoot
      .querySelector('dialog')!
      .dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete

    expect(dialog(shell)).toBeNull()
    expect(shell.shadowRoot!.activeElement).toBe(versionButton(shell))
    shell.remove()
  })

  it('shows the projected version and build facts once a snapshot arrives', async () => {
    consoleStore.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(snapshotFrame(doc([program('alpha', 'web')])))
    await tick()

    const shell = await mount()
    const button = versionButton(shell)
    expect(button.textContent?.trim()).toBe('v0.1.0')

    button.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, composed: true }))
    await tick()
    await shell.updateComplete

    const text = dialog(shell)!.shadowRoot!.textContent!.replace(/\s+/g, ' ')
    expect(text).toContain('git 提交')
    expect(text).toContain('02d37e02dedc')
    expect(text).toContain('/run/appkeeper/1000/ak.sock')
    shell.remove()
  })

  it('opens the dialog with Enter and Space without double-firing', async () => {
    const shell = await mount()
    const button = versionButton(shell)

    button.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await tick()
    await shell.updateComplete
    expect(dialog(shell)).not.toBeNull()

    // Close again, then Space.
    const host = dialog(shell) as unknown as { shadowRoot: ShadowRoot }
    host.shadowRoot.querySelector<HTMLButtonElement>('.close')!.click()
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete
    expect(dialog(shell)).toBeNull()

    versionButton(shell).dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }))
    await tick()
    await shell.updateComplete
    expect(dialog(shell)).not.toBeNull()
    shell.remove()
  })

  it('hides the version slot on narrow screens like the old brand caption', () => {
    const cssText = (AkApp.styles as unknown as { cssText: string }).cssText
    expect(cssText).toContain('.brand-block')
    expect(cssText).toMatch(/@media \(max-width: 720px\)[\s\S]*\.version\s*\{\s*display: none/)
    // Alignment to the app name: mark width + brand gap.
    expect(cssText).toContain('margin-left: calc(var(--ak-space-2) + 28px + var(--ak-space-3))')
  })

  // -- fix-webui-detail-and-bar-layout 4.2 ---------------------------------

  it('gives the version slot a double-click affordance (design D4)', () => {
    const cssText = (AkApp.styles as unknown as { cssText: string }).cssText
    // It is a control: pointer cursor, and hover/focus brighten + underline.
    expect(cssText).toMatch(/\.version\s*\{[^}]*cursor:\s*pointer/)
    expect(cssText).toMatch(/\.version:hover,[\s\S]{0,140}color:\s*var\(--ak-text\)/)
    expect(cssText).toMatch(/\.version:hover,[\s\S]{0,180}text-decoration:\s*underline/)
    // The old dim-on-hover rule (which read as "disabled") is gone.
    expect(cssText).not.toMatch(/\.version:hover\s*\{[^}]*color:\s*var\(--ak-text-dim\)/)
  })
})

describe('shell convergence after a removal (guard-remove-until-stopped 4.3)', () => {
  let ws: FakeWebSocket

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, json: async () => doc([]) }))
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/app/alpha')
    // `ak-app` binds the shared singleton store.
    consoleStore.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(snapshotFrame(doc([program('alpha', 'web'), program('beta', 'job')])))
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function sidebarApps(el: AkApp): string[] {
    const tree = el.shadowRoot!.querySelector('ak-console-tree') as unknown as {
      shadowRoot: ShadowRoot
    }
    return [...tree.shadowRoot.querySelectorAll('.app-link')].map((a) =>
      [...a.querySelectorAll('span')]
        .filter((s) => !s.classList.contains('count') && s.getAttribute('aria-hidden') !== 'true')
        .map((s) => s.textContent!.trim())
        .join(''),
    )
  }

  it('drops the removed app from the sidebar and leaves the dead page', async () => {
    const shell = await mountShell()
    expect(sidebarApps(shell)).toEqual(['alpha', 'beta'])

    // The removal lands as a STATUS delta (another client removed alpha).
    ws.serverFrame(
      statusFrame({ programs: [], removed: ['web'], apps_gone: ['alpha'] }),
    )
    await tick()
    await shell.updateComplete
    await shell.updateComplete
    await tick()
    await shell.updateComplete

    expect(sidebarApps(shell)).toEqual(['beta'])
    expect(location.pathname).toBe('/app/beta')
    expect(shell.shadowRoot!.querySelector('ak-app-overview')).not.toBeNull()
    expect(
      (shell.shadowRoot!.querySelector('ak-app-overview') as unknown as { app: string }).app,
    ).toBe('beta')
    shell.remove()
  })

  it('keeps an app that is registered but declares no programs', async () => {
    history.replaceState({}, '', '/app/empty')
    ws.serverFrame(snapshotFrame(doc([program('empty', 'placeholder')])))
    await tick()
    const shell = await mountShell()
    // No removal signal: an app whose programs were deleted by an apply keeps
    // its record and its (empty) overview.
    ws.serverFrame(statusFrame({ programs: [], removed: ['placeholder'] }))
    await tick()
    await shell.updateComplete
    expect(consoleStore.wasAppRemoved('empty')).toBe(false)
    expect(location.pathname).toBe('/app/empty')
    shell.remove()
  })

  it('falls back to the dashboard when no app is left', async () => {
    const shell = await mountShell()
    ws.serverFrame(
      statusFrame({ programs: [], removed: ['web', 'job'], apps_gone: ['alpha', 'beta'] }),
    )
    await tick()
    await shell.updateComplete
    await shell.updateComplete

    expect(sidebarApps(shell)).toEqual([])
    expect(location.pathname).toBe('/')
    expect(shell.shadowRoot!.querySelector('ak-dashboard')).not.toBeNull()
    shell.remove()
  })
})

// -- add-standalone-programs 6.1/6.2/6.4: no app parent, app-less route ------

describe('standalone records in the sidebar and router', () => {
  function standalone(name: string, state = 'stopped'): ProgramInfo {
    return { ...program('', name), state, standalone: true }
  }

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    // Fully offline: no REST fallback may inject a projection behind the
    // assertions (the shared store keeps the last doc across tests).
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/')
    consoleStore.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(
      snapshotFrame(
        doc([program('alpha', 'web'), standalone('serve', 'fatal'), standalone('npx')]),
      ),
    )
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function treeOf(shell: AkApp): ShadowRoot {
    const tree = shell.shadowRoot!.querySelector('ak-console-tree') as unknown as {
      shadowRoot: ShadowRoot
    }
    return tree.shadowRoot
  }

  function detailOf(shell: AkApp): {
    app: string
    program: string
    shadowRoot: ShadowRoot
    updateComplete: Promise<unknown>
  } {
    return shell.shadowRoot!.querySelector('ak-program-detail') as unknown as {
      app: string
      program: string
      shadowRoot: ShadowRoot
      updateComplete: Promise<unknown>
    }
  }

  it('lists standalone programs as top-level nodes, not as an app group', async () => {
    const shell = await mountShell()
    const tree = treeOf(shell)
    // The only app node is the real app; the empty app name forges nothing.
    expect([...tree.querySelectorAll('.app-link')].map((a) => a.getAttribute('href'))).toEqual([
      '/app/alpha',
    ])

    const section = tree.querySelector('section.standalone')!
    expect(section.textContent).toContain('散装程序')
    const rows = [...section.querySelectorAll('a.prog')]
    expect(rows.map((a) => a.getAttribute('data-program'))).toEqual(['npx', 'serve'])
    expect(rows.map((a) => a.getAttribute('href'))).toEqual([
      '/program/npx',
      '/program/serve',
    ])
    // Same node contract as an app-internal program (dot + state hooks).
    expect(rows[1]!.getAttribute('data-state')).toBe('fatal')
    expect(rows[1]!.querySelector('.dot')).not.toBeNull()
    shell.remove()
  })

  it('routes a standalone node to the app-less detail page', async () => {
    const shell = await mountShell()
    treeOf(shell).querySelector<HTMLAnchorElement>('a.prog[data-program="npx"]')!.click()
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete

    expect(location.pathname).toBe('/program/npx')
    const detail = detailOf(shell)
    expect(detail).not.toBeNull()
    expect(detail.app).toBe('')
    expect(detail.program).toBe('npx')
    await detail.updateComplete

    // No forged app affiliation: the app segment reads 「散装程序」 (never a
    // bare `-` placeholder) and is not a link.
    const crumb = detail.shadowRoot.querySelector('.crumb')!
    expect(crumb.textContent?.trim()).toBe('散装程序')
    expect(crumb.getAttribute('href')).toBeNull()
    // The standalone record gets its own removal entry.
    const remove = detail.shadowRoot.querySelector<HTMLButtonElement>(
      'button[data-kind="remove"]',
    )
    expect(remove).not.toBeNull()
    expect(remove!.textContent).toContain('移除程序')
    shell.remove()
  })

  it('keeps the app breadcrumb and hides removal for an in-app program', async () => {
    const shell = await mountShell()
    navigate('/app/alpha/program/web')
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete

    const detail = detailOf(shell)
    await detail.updateComplete
    expect(detail.app).toBe('alpha')
    expect(detail.shadowRoot.querySelector('.crumb')!.textContent?.trim()).toBe('alpha')
    expect(detail.shadowRoot.querySelector('button[data-kind="remove"]')).toBeNull()
    shell.remove()
  })
})

// -- add-webui-launch-command 6.4: bootstrap gates the first request --------

describe('launch URL bootstrap precedes the first console request (6.4)', () => {
  let answerAuth!: (res: Response) => void
  let calls: string[] = []

  beforeEach(() => {
    history.replaceState({}, '', '/?token=boot-tok&view=apps')
    localStorage.clear()
    resetAuth()
    resetBootstrap()
    FakeWebSocket.instances = []
    calls = []
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal(
      'fetch',
      vi.fn((input: RequestInfo | URL) => {
        calls.push(String(input))
        return new Promise<Response>((resolve) => {
          answerAuth = resolve
        })
      }),
    )
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    resetBootstrap()
    resetAuth()
    localStorage.clear()
    history.replaceState({}, '', '/')
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  it('exchanges ?token= before store.start and strips it immediately', async () => {
    const shell = document.createElement('ak-app') as AkApp
    document.body.appendChild(shell)
    await shell.updateComplete

    // The exchange is in flight; no console transport has started yet.
    expect(calls).toEqual(['/api/auth'])
    expect(FakeWebSocket.instances).toHaveLength(0)
    // The token left the address bar before the network answer arrived.
    expect(location.search).toBe('?view=apps')
    expect(localStorage.getItem(STORED_TOKEN_KEY)).toBeNull()

    answerAuth(new Response('{}', { status: 200 }))
    await tick()
    await tick()

    expect(FakeWebSocket.instances.length).toBeGreaterThan(0)
    expect(localStorage.getItem(STORED_TOKEN_KEY)).toBe('boot-tok')
    shell.remove()
  })
})


// -- refine-webui-visual-actions 3.3: result panel survives navigation ------

describe('custom action result panel at the shell layer (refine 3.3)', () => {
  let ws: FakeWebSocket

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: true,
        json: async () => ({
          program: 'web',
          action: 'poke',
          exit_code: 0,
          duration_ms: 12,
          timed_out: false,
          output: 'ok\n',
        }),
      }),
    )
    FakeWebSocket.instances = []
    localStorage.clear()
    history.replaceState({}, '', '/app/alpha')
    consoleStore.clearActionOutcomes()
    consoleStore.start()
    ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(snapshotFrame(doc([program('alpha', 'web')])))
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    consoleStore.clearActionOutcomes()
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  it('keeps the result card after a route change until the user closes it', async () => {
    await consoleStore.runAction('web', 'poke')

    const shell = document.createElement('ak-app') as AkApp
    document.body.appendChild(shell)
    await shell.updateComplete

    const panel = (): { shadowRoot: ShadowRoot } =>
      shell.shadowRoot!.querySelector('ak-action-results') as unknown as { shadowRoot: ShadowRoot }
    expect(panel().shadowRoot.textContent).toContain('web.poke')

    // Another route: the shell (and the panel) stays mounted.
    navigate('/')
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete
    expect(location.pathname).toBe('/')
    expect(panel().shadowRoot.textContent).toContain('web.poke')

    panel().shadowRoot.querySelector<HTMLButtonElement>('.close')!.click()
    await tick()
    await shell.updateComplete
    expect(panel().shadowRoot.querySelector('.card')).toBeNull()
    shell.remove()
  })
})

// -- webui-navigation-density-and-theme 3.1/3.2: narrow drawer ---------------

describe('narrow-screen navigation drawer (3.1/3.2)', () => {
  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    localStorage.clear()
    history.replaceState({}, '', '/app/alpha/program/web')
    consoleStore.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(
      snapshotFrame(
        doc([
          program('alpha', 'web'),
          program('alpha', 'worker'),
          program('beta', 'job'),
          { ...program('', 'serve'), standalone: true },
        ]),
      ),
    )
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    document.documentElement.classList.add('wa-dark')
    localStorage.clear()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function nav(shell: AkApp): HTMLElement {
    return shell.shadowRoot!.querySelector('nav')!
  }

  function toggle(shell: AkApp): HTMLButtonElement {
    return shell.shadowRoot!.querySelector<HTMLButtonElement>('.nav-toggle')!
  }

  function treeOf(shell: AkApp): ShadowRoot {
    const tree = shell.shadowRoot!.querySelector('ak-console-tree') as unknown as {
      shadowRoot: ShadowRoot
    }
    return tree.shadowRoot
  }

  it('starts collapsed with no drawer or scrim, and shows the current selection', async () => {
    const shell = await mountShell()
    expect(nav(shell).getAttribute('data-nav-open')).toBe('false')
    expect(toggle(shell).getAttribute('aria-expanded')).toBe('false')
    expect(shell.shadowRoot!.querySelector('.nav-scrim')).toBeNull()
    // Collapsed state still names the selected node.
    expect(toggle(shell).querySelector('.nav-current')?.textContent?.trim()).toBe('alpha / web')

    // The narrow breakpoint hides the tree in the flow and returns it as an
    // absolutely-positioned overlay only while open (design D3).
    const css = (AkApp.styles as unknown as { cssText: string }).cssText
    expect(css).toMatch(/@media \(max-width: 720px\)[\s\S]*\.tree\s*\{[\s\S]*display:\s*none/)
    expect(css).toMatch(/nav\[data-nav-open='true'\] \.tree\s*\{[\s\S]*position:\s*absolute/)
    shell.remove()
  })

  it('expands to list every app and program (including standalone) and closes on scrim', async () => {
    const shell = await mountShell()
    toggle(shell).click()
    await shell.updateComplete

    expect(nav(shell).getAttribute('data-nav-open')).toBe('true')
    expect(toggle(shell).getAttribute('aria-expanded')).toBe('true')
    const hrefs = [...treeOf(shell).querySelectorAll('a')].map((a) => a.getAttribute('href'))
    expect(hrefs).toEqual(
      expect.arrayContaining([
        '/app/alpha',
        '/app/beta',
        '/app/alpha/program/web',
        '/app/alpha/program/worker',
        '/app/beta/program/job',
        '/program/serve',
      ]),
    )

    // Clicking outside (the scrim) closes it and removes the blocker.
    const scrim = shell.shadowRoot!.querySelector<HTMLDivElement>('.nav-scrim')!
    expect(scrim).not.toBeNull()
    scrim.click()
    await shell.updateComplete
    expect(nav(shell).getAttribute('data-nav-open')).toBe('false')
    expect(shell.shadowRoot!.querySelector('.nav-scrim')).toBeNull()
    // The content column is back to normal interaction (no blocker left).
    expect(shell.shadowRoot!.querySelector('.outlet')).not.toBeNull()
    shell.remove()
  })

  it('closes on Escape and returns focus to the toggle', async () => {
    const shell = await mountShell()
    const btn = toggle(shell)
    btn.click()
    await shell.updateComplete

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await shell.updateComplete
    expect(nav(shell).getAttribute('data-nav-open')).toBe('false')
    expect(shell.shadowRoot!.activeElement).toBe(btn)
    shell.remove()
  })

  it('closes after a node selection', async () => {
    const shell = await mountShell()
    toggle(shell).click()
    await shell.updateComplete

    treeOf(shell).querySelector<HTMLAnchorElement>('a.prog[data-program="worker"]')!.click()
    await tick()
    await shell.updateComplete
    await tick()
    await shell.updateComplete

    expect(nav(shell).getAttribute('data-nav-open')).toBe('false')
    expect(location.pathname).toBe('/app/alpha/program/worker')
    shell.remove()
  })

  it('focuses and expands the drawer toggle from the keyboard', async () => {
    const shell = await mountShell()
    const btn = toggle(shell)
    expect(btn.tagName).toBe('BUTTON')
    btn.focus()
    expect(shell.shadowRoot!.activeElement).toBe(btn)

    btn.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await shell.updateComplete
    expect(nav(shell).getAttribute('data-nav-open')).toBe('true')

    // Space toggles it back; a keypress must not double-fire via click.
    btn.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }))
    await shell.updateComplete
    expect(nav(shell).getAttribute('data-nav-open')).toBe('false')
    shell.remove()
  })

  it('keeps the wide two-column layout contract unchanged (3.3 structural)', () => {
    const css = (AkApp.styles as unknown as { cssText: string }).cssText
    // Wide: a fixed-width sticky sidebar beside the content column…
    expect(css).toMatch(/nav\s*\{[\s\S]*width:\s*220px/)
    expect(css).toMatch(/nav\s*\{[\s\S]*position:\s*sticky/)
    // …and the toggle/scrim stay hidden outside the narrow breakpoint.
    expect(css).toMatch(/\.nav-toggle\s*\{\s*display:\s*none/)
    expect(css).toMatch(/\.nav-scrim\s*\{\s*display:\s*none/)
  })
})

// -- webui-navigation-density-and-theme 4.1/4.3: theme switch ---------------

describe('brand-slot theme switch (4.1/4.3)', () => {
  beforeEach(() => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    localStorage.clear()
    document.documentElement.classList.add('wa-dark')
    history.replaceState({}, '', '/')
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    document.documentElement.classList.add('wa-dark')
    localStorage.clear()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function themeBtn(shell: AkApp, mode: string): HTMLButtonElement {
    return shell.shadowRoot!.querySelector<HTMLButtonElement>(`.theme-btn[data-mode="${mode}"]`)!
  }

  it('offers system/dark/light, defaulting to system', async () => {
    const shell = await mountShell()
    const buttons = [...shell.shadowRoot!.querySelectorAll<HTMLButtonElement>('.theme-btn')]
    expect(buttons.map((b) => b.dataset.mode)).toEqual(['system', 'dark', 'light'])
    for (const b of buttons) {
      expect(b.tagName).toBe('BUTTON')
      expect(b.getAttribute('aria-label')).toBeTruthy()
    }
    expect(themeBtn(shell, 'system').getAttribute('aria-pressed')).toBe('true')
    expect(themeBtn(shell, 'dark').getAttribute('aria-pressed')).toBe('false')
    shell.remove()
  })

  it('flips the wa-dark class and persists the chosen mode', async () => {
    const shell = await mountShell()
    themeBtn(shell, 'dark').click()
    await shell.updateComplete
    expect(document.documentElement.classList.contains('wa-dark')).toBe(true)
    expect(localStorage.getItem('ak:theme')).toBe('dark')
    expect(themeBtn(shell, 'dark').getAttribute('aria-pressed')).toBe('true')

    themeBtn(shell, 'light').click()
    await shell.updateComplete
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)
    expect(localStorage.getItem('ak:theme')).toBe('light')
    expect(themeBtn(shell, 'light').getAttribute('aria-pressed')).toBe('true')

    // Back to system: the OS preference decides again (dark in the test env).
    themeBtn(shell, 'system').click()
    await shell.updateComplete
    expect(localStorage.getItem('ak:theme')).toBe('system')
    shell.remove()
  })

  it('keeps the chosen mode across a reload (pre-paint + fresh mount)', async () => {
    const shell = await mountShell()
    themeBtn(shell, 'light').click()
    await shell.updateComplete
    shell.remove()

    // Simulate a fresh page: the pre-paint script re-derives the class.
    document.documentElement.classList.add('wa-dark')
    applyThemeMode()
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)

    const fresh = await mountShell()
    expect(themeBtn(fresh, 'light').getAttribute('aria-pressed')).toBe('true')
    fresh.remove()
  })

  it('stays visible and keyboard-operable on narrow screens (4.3)', async () => {
    const css = (AkApp.styles as unknown as { cssText: string }).cssText
    expect(css).toMatch(/\.theme-switch\s*\{[^}]*display:\s*inline-flex/)
    expect(css).not.toMatch(/\.theme-switch\s*\{[^}]*display:\s*none/)

    const shell = await mountShell()
    const btn = themeBtn(shell, 'light')
    btn.focus()
    expect(shell.shadowRoot!.activeElement).toBe(btn)
    btn.click()
    await shell.updateComplete
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)
    shell.remove()
  })
})

// -- webui-resilience-and-log-reading 2.1/2.2: banners live in the shell -----

describe('degraded-transport banners (webui-resilience D1)', () => {
  /** The three routed surfaces the spec requires the prompt to cover. */
  const PATHS = ['/', '/app/alpha', '/app/alpha/program/web']

  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ ok: true, json: async () => doc([program('alpha', 'web')]) }),
    )
    FakeWebSocket.instances = []
    history.replaceState({}, '', '/')
    consoleStore.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(snapshotFrame(doc([program('alpha', 'web')])))
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    history.replaceState({}, '', '/')
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function banners(shell: AkApp): HTMLElement[] {
    return [...shell.shadowRoot!.querySelectorAll<HTMLElement>('.banner')]
  }

  async function route(shell: AkApp, path: string): Promise<void> {
    navigate(path)
    await tick()
    await shell.updateComplete
  }

  it('shows exactly one poll prompt on every route, then drops it on recovery', async () => {
    const shell = await mountShell()
    for (const path of PATHS) await route(shell, path)
    // Live: no prompt anywhere.
    expect(banners(shell)).toHaveLength(0)

    // WS dies with a projection in hand → poll fallback (the fetch answers).
    FakeWebSocket.instances.at(-1)!.close()
    await tick()
    await shell.updateComplete

    for (const path of PATHS) {
      await route(shell, path)
      const shown = banners(shell)
      expect(shown).toHaveLength(1)
      expect(shown[0]!.dataset.mode).toBe('poll')
      expect(shown[0]!.getAttribute('role')).toBe('status')
      // The prompt is shell-level — never duplicated inside the routed view.
      for (const view of shell.shadowRoot!.querySelectorAll('.outlet > *')) {
        expect((view as HTMLElement).shadowRoot?.querySelector('.banner') ?? null).toBeNull()
      }
    }

    // Recovery: the client reconnects and a fresh snapshot flips it back live.
    await new Promise((r) => setTimeout(r, 600))
    const reconnected = FakeWebSocket.instances.at(-1)!
    reconnected.serverOpen()
    reconnected.serverFrame(snapshotFrame(doc([program('alpha', 'web')])))
    await tick()
    await shell.updateComplete
    expect(banners(shell)).toHaveLength(0)
    shell.remove()
  })

  it('shows exactly one offline prompt on every route when the backend is unreachable', async () => {
    const shell = await mountShell()
    // The socket closes and the polling fallback cannot reach the API → offline.
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances.at(-1)!.close()
    await new Promise((r) => setTimeout(r, 10))
    await shell.updateComplete

    for (const path of PATHS) {
      await route(shell, path)
      const shown = banners(shell)
      expect(shown).toHaveLength(1)
      expect(shown[0]!.dataset.mode).toBe('offline')
      expect(shown[0]!.getAttribute('role')).toBe('alert')
    }

    // Recovery: the API answers again and a fresh snapshot clears the prompt.
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ ok: true, json: async () => doc([program('alpha', 'web')]) }),
    )
    await new Promise((r) => setTimeout(r, 600))
    const reconnected = FakeWebSocket.instances.at(-1)!
    reconnected.serverOpen()
    reconnected.serverFrame(snapshotFrame(doc([program('alpha', 'web')])))
    await tick()
    await shell.updateComplete
    expect(banners(shell)).toHaveLength(0)
    shell.remove()
  })
})

// -- webui-overview-redesign 2.3: sidebar collapse --------------------------

describe('wide-screen sidebar collapse (webui-ui: 侧栏折叠与紧凑行)', () => {
  beforeEach(async () => {
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket)
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')))
    FakeWebSocket.instances = []
    localStorage.clear()
    history.replaceState({}, '', '/app/alpha/program/web')
    consoleStore.start()
    const ws = FakeWebSocket.instances[0]!
    ws.serverOpen()
    ws.serverFrame(
      snapshotFrame(
        doc([
          program('alpha', 'web'),
          program('alpha', 'worker'),
          program('beta', 'job'),
          { ...program('', 'serve'), standalone: true },
        ]),
      ),
    )
    await tick()
  })

  afterEach(() => {
    consoleStore.stop()
    document.body.innerHTML = ''
    localStorage.clear()
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mountShell(): Promise<AkApp> {
    const el = document.createElement('ak-app') as AkApp
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function nav(shell: AkApp): HTMLElement {
    return shell.shadowRoot!.querySelector('nav')!
  }

  function collapseToggle(shell: AkApp): HTMLButtonElement {
    return shell.shadowRoot!.querySelector<HTMLButtonElement>('.nav-collapse')!
  }

  it('collapses to a rail, persists the choice and keeps the selection identifiable', async () => {
    const shell = await mountShell()
    expect(nav(shell).getAttribute('data-collapsed')).toBe('false')
    const toggle = collapseToggle(shell)
    // An icon-only control keeps its accessible name.
    expect(toggle.getAttribute('aria-label')).toBe('折叠侧栏')
    expect(toggle.getAttribute('aria-pressed')).toBe('false')
    expect(toggle.querySelector('svg')?.childElementCount ?? 0).toBeGreaterThan(0)

    toggle.click()
    await shell.updateComplete
    expect(nav(shell).getAttribute('data-collapsed')).toBe('true')
    expect(toggle.getAttribute('aria-pressed')).toBe('true')
    expect(toggle.getAttribute('aria-label')).toBe('展开侧栏')
    // Persisted for the next visit.
    expect(localStorage.getItem('ak.sidebar_collapsed')).toBe('true')

    // The rail keeps one node per app/standalone program and marks the
    // current selection — colour is not the only channel (aria-label).
    const rail = shell.shadowRoot!.querySelector('.rail')!
    expect([...rail.querySelectorAll('a')].map((a) => a.getAttribute('href'))).toEqual([
      '/app/alpha',
      '/app/beta',
      '/program/serve',
    ])
    const active = rail.querySelector('[data-active="true"]')!
    expect(active.getAttribute('href')).toBe('/app/alpha')
    expect(active.getAttribute('aria-label')).toBe('alpha')
    expect(active.getAttribute('title')).toBe('alpha')

    // A fresh mount reads the persisted state.
    shell.remove()
    const fresh = await mountShell()
    expect(nav(fresh).getAttribute('data-collapsed')).toBe('true')

    // Expanding restores the tree with the selection intact.
    collapseToggle(fresh).click()
    await fresh.updateComplete
    expect(nav(fresh).getAttribute('data-collapsed')).toBe('false')
    const tree = fresh.shadowRoot!.querySelector('ak-console-tree') as unknown as {
      shadowRoot: ShadowRoot
    }
    expect(
      tree.shadowRoot.querySelector('a.prog[data-active="true"]')?.getAttribute('data-program'),
    ).toBe('web')
    fresh.remove()
  })

  it('ships the collapsed rail styles and hides the tree (structural)', () => {
    const css = (AkApp.styles as unknown as { cssText: string }).cssText
    // The rail frees the content column: the nav narrows and the tree leaves
    // the flow, so the outlet takes the width back.
    expect(css).toMatch(/nav\[data-collapsed='true'\]\s*\{[\s\S]{0,80}width:\s*56px/)
    expect(css).toMatch(/nav\[data-collapsed='true'\][^{]*ak-console-tree[\s\S]{0,220}display:\s*none/)
    // Every rail node is one compact row.
    expect(css).toMatch(/\.rail-node\s*\{[\s\S]{0,160}height:\s*var\(--ak-row-h/)
  })
})

