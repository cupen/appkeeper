// @vitest-environment happy-dom
//
// webui-ui: 全局程序总览 / 列表行快捷操作 — the shared program table owns
// column order, placeholders, status badges, the rate-window switch and the
// row-tail actions. Both routed views consume it, so these assertions cover
// the contract they rely on.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import './program-table.js'
import { AkProgramTable, type ProgramSelectDetail } from './program-table.js'
import type { AkActionMenu } from './action-menu.js'
import type { ConsoleStore } from '../lib/store.js'
import type { MetricsHistoryDoc, ProgramInfo } from '../lib/types.js'
import type { AkRateWindow } from './rate-window.js'

function program(name: string, overrides: Partial<ProgramInfo> = {}): ProgramInfo {
  return {
    app: 'demo',
    name,
    state: 'running',
    pid: 42,
    unhealthy: false,
    uptime_secs: 65,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: 12.34,
    mem_bytes: 1024 * 1024,
    log_rate: {
      out: { w1: 1, w10: 2, w60: 3, w300: 4 },
      err: { w1: 0, w10: 0, w60: 0, w300: 0 },
    },
    command: 'sleep 300',
    args: [],
    work_dir: '',
    ...overrides,
  }
}

function stubStore(): { store: ConsoleStore; action: ReturnType<typeof vi.fn> } {
  const action = vi.fn().mockResolvedValue('ok')
  return { store: { programAction: action } as unknown as ConsoleStore, action }
}

/** Controllable store for the busy/confirm paths. */
function gatedStore(): {
  store: ConsoleStore
  action: ReturnType<typeof vi.fn>
  gate: { resolve: (t: string) => void; reject: (e: Error) => void }
} {
  let resolve!: (t: string) => void
  let reject!: (e: Error) => void
  const gate = {
    resolve: (t: string) => resolve(t),
    reject: (e: Error) => reject(e),
  }
  const action = vi.fn().mockImplementation(
    () =>
      new Promise<string>((res, rej) => {
        resolve = res
        reject = rej
      }),
  )
  return { store: { programAction: action } as unknown as ConsoleStore, action, gate }
}

async function openMenuByRowClick(
  el: AkProgramTable,
  row = 0,
): Promise<{ prevented: boolean }> {
  const tr = el.shadowRoot!.querySelectorAll('tbody tr[data-program]')[row] as HTMLElement
  const prevented = !tr.dispatchEvent(
    new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 24, clientY: 24 }),
  )
  await el.updateComplete
  return { prevented }
}

/** The shared switch inside a plain-mode table's title bar. */
function rateControl(el: AkProgramTable): HTMLInputElementLike {
  const host = el.shadowRoot!.querySelector('ak-rate-window') as AkRateWindow | null
  expect(host).not.toBeNull()
  const select = host!.shadowRoot!.querySelector('ak-select.rate-select')
  expect(select).not.toBeNull()
  return select as unknown as HTMLInputElementLike
}

interface HTMLInputElementLike {
  value: string
  dispatchEvent(e: Event): boolean
}

function menuEl(el: AkProgramTable): AkActionMenu {
  return el.shadowRoot!.querySelector('ak-action-menu')!
}

function menuItems(el: AkProgramTable): HTMLButtonElement[] {
  return [...menuEl(el).overlayRoot.querySelectorAll<HTMLButtonElement>('.menu-item[data-kind]')]
}

function confirmButton(el: AkProgramTable): HTMLButtonElement | null {
  return menuEl(el).overlayRoot.querySelector<HTMLButtonElement>('.confirm-action')
}

describe('program-table', () => {
  beforeEach(() => {
    localStorage.clear()
  })
  afterEach(() => {
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  async function mount(props: Partial<AkProgramTable> = {}): Promise<AkProgramTable> {
    const el = document.createElement('ak-program-table') as AkProgramTable
    el.programs = [program('web')]
    Object.assign(el, props)
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  function headers(el: AkProgramTable): string[] {
    return [...el.shadowRoot!.querySelectorAll('thead th')].map((th) =>
      (th.textContent ?? '').trim(),
    )
  }

  function cells(el: AkProgramTable, index = 0): HTMLElement[] {
    return [...el.shadowRoot!.querySelectorAll(`tbody tr[data-program]`)[index]!.querySelectorAll('td')]
  }

  it('renders the documented column order with no app column in either mode', async () => {
    const expected = [
      '程序',
      '状态',
      '重启',
      '运行时长',
      'CPU',
      '内存',
      '输出/秒',
      '错误/秒',
      '',
    ]
    const plain = await mount()
    expect(headers(plain)).toEqual(expected)
    plain.remove()

    // Card mode (an app card's body) reuses the same header row.
    const card = await mount({ card: true })
    expect(headers(card)).toEqual(expected)
    expect(card.shadowRoot!.querySelectorAll('thead th')).toHaveLength(9)
    card.remove()
  })

  it('renders the body alone in card mode (no panel chrome, no title bar)', async () => {
    const el = await mount({ card: true })
    // The app card supplies the surface and the head; the body adds neither
    // (design D7: 不渲染表头工具条).
    expect(el.shadowRoot!.querySelector('.panel')).toBeNull()
    expect(el.shadowRoot!.querySelector('.table-head')).toBeNull()
    expect(el.shadowRoot!.querySelector('ak-select')).toBeNull()
    expect(el.shadowRoot!.querySelectorAll('table')).toHaveLength(1)
    // The row hooks the cards rely on are untouched, and no app column is
    // rendered (webui-ui: 不渲染冗余应用列).
    const row = el.shadowRoot!.querySelector('tbody tr[data-program]')!
    expect(row.getAttribute('data-app')).toBe('demo')
    expect(row.getAttribute('data-program')).toBe('web')
    expect(row.querySelector('td.status ak-status-badge')).not.toBeNull()
    expect(row.querySelector('td.ops .op-trigger')).not.toBeNull()
    expect(headers(el)).not.toContain('应用')
    el.remove()
  })

  it('draws inline CPU and memory trends from history, and none without it', async () => {
    const metrics: MetricsHistoryDoc = {
      seq: 3,
      step_ms: 1000,
      system: { ts: [1, 2, 3], cpu: [1, 1, 1], mem_used: [1, 1, 1], mem_total: [2, 2, 2] },
      programs: [
        {
          name: 'web',
          ts: [1000, 2000, 3000],
          cpu: [1, 2, 3],
          mem: [4, 5, 6],
          log_ts: [1000, 2000, 3000],
          out: [0, 1, 2],
          err: [0, 0, 0],
        },
      ],
    }
    const el = await mount({ card: true, metrics })
    const sparks = [...el.shadowRoot!.querySelectorAll('tbody tr[data-program] ak-sparkline')]
    // CPU + memory only: the log-rate columns stay values
    // (webui-ui: 资源利用率与日志速率展示).
    expect(sparks).toHaveLength(2)
    expect(sparks.map((s) => s.getAttribute('data-empty'))).toEqual(['false', 'false'])
    expect(sparks[0]!.getAttribute('data-points')).toBe('3')
    el.remove()

    // No history: no fabricated curve — the value cell keeps its placeholder.
    const bare = await mount({ card: true, metrics: null })
    expect(bare.shadowRoot!.querySelectorAll('ak-sparkline')).toHaveLength(0)
    expect(cells(bare)[4]!.textContent?.trim()).toBe('12.3%')
    bare.remove()
  })

  it('shows placeholders for absent metrics and keeps the restart count real', async () => {
    const el = await mount({
      programs: [
        program('idle', {
          state: 'stopped',
          pid: null,
          uptime_secs: 0,
          total_exits: 3,
          cpu_percent: null,
          mem_bytes: null,
          log_rate: {
            out: { w1: 0, w10: 0, w60: 0, w300: 0 },
            err: { w1: 0, w10: 0, w60: 0, w300: 0 },
          },
        }),
      ],
    })
    const tds = cells(el)
    expect(tds[2]!.textContent?.trim()).toBe('3')
    // uptime, CPU, memory, stdout, stderr — never fake zeros.
    expect(tds.slice(3, 8).map((td) => td.textContent?.trim())).toEqual(['—', '—', '—', '—', '—'])
    el.remove()
  })

  it('shows the backoff delay as secondary text beside the badge', async () => {
    const el = await mount({
      programs: [
        program('waiting', { state: 'backoff', pid: null, restart_backoff: 5 }),
        program('unknown-delay', { state: 'backoff', pid: null, restart_backoff: 0 }),
        program('web'),
      ],
    })
    const rows = [...el.shadowRoot!.querySelectorAll('tbody tr[data-program]')]
    // The countdown lives beside the pill, not inside it, and uses the
    // existing secondary note style (webui-ui: backoff 状态可见).
    const note = rows[0]!.querySelector('.status .note')
    expect(note?.textContent).toBe('5s 后重启')
    expect(rows[0]!.querySelector('ak-status-badge')).not.toBeNull()
    // Zero/unknown delays and non-backoff rows render no note.
    expect(rows[1]!.querySelector('.status .note')).toBeNull()
    expect(rows[2]!.querySelector('.status .note')).toBeNull()
    el.remove()
  })

  it('exposes row hooks and highlights fatal rows', async () => {
    const el = await mount({
      programs: [program('sick', { state: 'fatal', fatal_reason: 'start failed 5 times' })],
    })
    const row = el.shadowRoot!.querySelector('tbody tr[data-program]')!
    expect(row.getAttribute('data-app')).toBe('demo')
    expect(row.getAttribute('data-program')).toBe('sick')
    expect(row.getAttribute('data-status')).toBe('fatal')
    expect(row.getAttribute('data-fatal')).toBe('true')
    expect(row.querySelector('.status')!.textContent).toContain('start failed 5 times')
    el.remove()
  })

  it('renders the Chinese status word in a real badge (never an empty cell)', async () => {
    const el = await mount({
      programs: [program('web', { state: 'running' }), program('sick', { state: 'fatal' })],
    })
    const badges = [...el.shadowRoot!.querySelectorAll('td.status ak-status-badge')]
    expect(badges).toHaveLength(2)
    const labels = badges.map((b) => b.shadowRoot!.querySelector('.label')!.textContent)
    expect(labels).toEqual(['运行中', '故障'])
    for (const b of badges) {
      expect(b.shadowRoot!.querySelector('.badge')!.getAttribute('data-status')).toBeTruthy()
    }
    el.remove()
  })

  it('keeps the action column present (and fixed) whether or not actions are enabled', async () => {
    const withActions = await mount()
    const without = await mount({ actions: false })
    // Same column count: the reserved action column never appears/disappears.
    expect(withActions.shadowRoot!.querySelectorAll('thead th.ops')).toHaveLength(1)
    expect(without.shadowRoot!.querySelectorAll('thead th.ops')).toHaveLength(1)
    expect(cells(withActions).length).toBe(cells(without).length)
    expect(withActions.shadowRoot!.querySelector('td.ops button')).not.toBeNull()
    expect(without.shadowRoot!.querySelector('td.ops button')).toBeNull()
    withActions.remove()
    without.remove()
  })

  it('changes the rate columns when the title-bar window changes (prefs shared)', async () => {
    const el = await mount()
    const stdout = () => cells(el)[6]!.textContent?.trim()
    expect(stdout()).toBe('2.0/s')
    const select = rateControl(el)
    expect(select.value).toBe('10')
    select.value = '60'
    select.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    await el.updateComplete
    expect(stdout()).toBe('3.0/s')
    expect(localStorage.getItem('ak.rate_window_s')).toBe('60')
    el.remove()
  })

  it('follows the page-level window in card mode (a card carries no switch)', async () => {
    const el = await mount({ card: true })
    const rates = (): (string | undefined)[] =>
      [...el.shadowRoot!.querySelectorAll('tbody tr[data-program]')].map(
        (tr) => tr.querySelectorAll('td')[6]!.textContent?.trim(),
      )
    // The one switch lives on the page / card head, not in the body
    // (webui-ui: 卡片自身不带速率控件).
    expect(el.shadowRoot!.querySelector('ak-rate-window')).toBeNull()
    expect(rates()).toEqual(['2.0/s'])
    window.dispatchEvent(new CustomEvent('ak-rate-window', { detail: 60 }))
    await el.updateComplete
    expect(rates()).toEqual(['3.0/s'])
    el.remove()
  })

  it('keeps every table on the page on the same window', async () => {
    const first = await mount()
    const second = await mount()
    const select = rateControl(first)
    select.value = '1'
    select.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    await Promise.all([first.updateComplete, second.updateComplete])
    const mirror = rateControl(second)
    expect(mirror.value).toBe('1')
    expect(cells(second)[6]!.textContent?.trim()).toBe('1.0/s')
    first.remove()
    second.remove()
  })

  it('emits program-select on row click but not from the ⋯ trigger', async () => {
    const { store } = stubStore()
    const el = await mount({ store })
    const seen: ProgramSelectDetail[] = []
    el.addEventListener('program-select', (e) =>
      seen.push((e as CustomEvent<ProgramSelectDetail>).detail),
    )

    el.shadowRoot!.querySelector<HTMLElement>('td.status')!.click()
    expect(seen).toEqual([{ app: 'demo', program: 'web' }])

    el.shadowRoot!.querySelector<HTMLButtonElement>('.op-trigger')!.click()
    await el.updateComplete
    expect(seen).toHaveLength(1)
    el.remove()
  })

  it('renders a single ⋯ trigger with stable hooks, no resident button group', async () => {
    const el = await mount()
    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('td.ops .op-trigger')!
    expect(trigger).not.toBeNull()
    expect(trigger.getAttribute('data-program')).toBe('web')
    expect(trigger.getAttribute('aria-haspopup')).toBe('menu')
    expect(trigger.getAttribute('aria-label')).toContain('web')
    // No per-action row buttons anymore (webui-ui: 列表行快捷操作).
    expect(el.shadowRoot!.querySelectorAll('td.ops button')).toHaveLength(1)
    expect(el.shadowRoot!.querySelectorAll('td.ops button[data-kind]')).toHaveLength(0)
    // A stopping program offers nothing: no trigger cell content at all.
    const stopping = await mount({ programs: [program('web', { state: 'stopping' })] })
    expect(stopping.shadowRoot!.querySelector('td.ops .op-trigger')).toBeNull()
    stopping.remove()
    el.remove()
  })

  it('opens the same menu from the ⋯ trigger and from a row right-click', async () => {
    const { store, action } = stubStore()
    const el = await mount({ store })

    // ⋯ path.
    el.shadowRoot!.querySelector<HTMLButtonElement>('.op-trigger')!.click()
    await el.updateComplete
    expect(menuEl(el).isOpen).toBe(true)
    expect(menuItems(el).map((b) => b.dataset.kind)).toEqual(['stop', 'restart'])
    expect(el.shadowRoot!.querySelectorAll('ak-action-menu')).toHaveLength(1)
    // The row gets the defensive open marker while the menu is up.
    expect(el.shadowRoot!.querySelector('tbody tr[data-menu-open="true"]')).not.toBeNull()

    // Esc closes it (document-level key handler), then the right-click path
    // opens the SAME menu with the same items (webui-ui: 双入口同一菜单).
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await el.updateComplete
    expect(menuEl(el).isOpen).toBe(false)
    expect(el.shadowRoot!.querySelector('tbody tr[data-menu-open="true"]')).toBeNull()

    const { prevented } = await openMenuByRowClick(el)
    expect(prevented).toBe(true) // the native context menu is suppressed
    expect(menuEl(el).isOpen).toBe(true)
    expect(menuItems(el).map((b) => b.dataset.kind)).toEqual(['stop', 'restart'])
    expect(action).not.toHaveBeenCalled()
    el.remove()
  })

  it('right-clicking a stopping row does not open an empty menu', async () => {
    const el = await mount({ programs: [program('web', { state: 'stopping' })] })
    const { prevented } = await openMenuByRowClick(el)
    expect(prevented).toBe(true)
    expect(menuEl(el).isOpen).toBe(false)
    el.remove()
  })

  it('swallows the dismiss click that closes the menu without navigating or POSTing', async () => {
    const { store, action } = stubStore()
    const el = await mount({ store })
    const seen: ProgramSelectDetail[] = []
    el.addEventListener('program-select', (e) =>
      seen.push((e as CustomEvent<ProgramSelectDetail>).detail),
    )
    // Freeze the clock around the dismissal so the window is deterministic.
    const now = vi.spyOn(performance, 'now').mockReturnValue(5000)

    await openMenuByRowClick(el)
    // The closing gesture: pointerdown outside (captured) closes the menu,
    // then the SAME interaction's click lands on the row.
    document.body.dispatchEvent(
      new MouseEvent('pointerdown', { bubbles: true, composed: true }),
    )
    await el.updateComplete
    expect(menuEl(el).isOpen).toBe(false)
    const tr = el.shadowRoot!.querySelector('tbody tr[data-program]') as HTMLElement
    tr.dispatchEvent(new MouseEvent('click', { bubbles: true, composed: true, button: 0 }))
    await el.updateComplete
    expect(seen).toEqual([]) // the dismissal click must not navigate
    expect(action).not.toHaveBeenCalled() // …nor POST anything

    // A normal click once the window has passed still navigates.
    now.mockReturnValue(5200)
    tr.dispatchEvent(new MouseEvent('click', { bubbles: true, composed: true, button: 0 }))
    await el.updateComplete
    expect(seen).toEqual([{ app: 'demo', program: 'web' }])
    now.mockRestore()
    el.remove()
  })

  it('confirms destructive actions inside the menu before requesting anything', async () => {
    const { store, action, gate } = gatedStore()
    const el = await mount({ store })

    await openMenuByRowClick(el)
    menuItems(el)[0]!.click() // 停止
    await el.updateComplete
    expect(action).not.toHaveBeenCalled()
    // The inline confirm names the program and carries the red action colour.
    const confirm = confirmButton(el)!
    expect(confirm).not.toBeNull()
    expect(confirm.dataset.kind).toBe('stop')
    expect(menuEl(el).overlayRoot.textContent).toContain('web')

    // Cancel: zero side effects, back to the item list.
    menuEl(el).overlayRoot.querySelector<HTMLButtonElement>('.confirm-cancel')!.click()
    await el.updateComplete
    expect(action).not.toHaveBeenCalled()
    expect(menuItems(el)).toHaveLength(2)

    // Confirm: the request goes out, the result rides the table's feedback strip.
    menuItems(el)[0]!.click()
    await el.updateComplete
    confirmButton(el)!.click()
    await el.updateComplete
    expect(action).toHaveBeenCalledWith('web', 'stop')
    gate.resolve('ok')
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    expect(menuEl(el).isOpen).toBe(false)
    const feedback = el.shadowRoot!.querySelector('.table-feedback')!
    expect(feedback.getAttribute('role')).toBe('status')
    expect(feedback.textContent).toContain('ok')
    el.remove()
  })

  it('starts a stopped program from the menu without a confirmation step', async () => {
    const { store, action } = stubStore()
    const el = await mount({ store, programs: [program('web', { state: 'stopped' })] })

    el.shadowRoot!.querySelector<HTMLButtonElement>('.op-trigger')!.click()
    await el.updateComplete
    expect(menuItems(el).map((b) => b.dataset.kind)).toEqual(['start'])
    menuItems(el)[0]!.click()
    await el.updateComplete
    expect(confirmButton(el)).toBeNull()
    expect(action).toHaveBeenCalledWith('web', 'start')
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    expect(menuEl(el).isOpen).toBe(false)
    expect(el.shadowRoot!.querySelector('.table-feedback')!.textContent).toContain('ok')
    el.remove()
  })

  it('surfaces an action failure in an alert strip instead of failing silently', async () => {
    const { store, gate } = gatedStore()
    const el = await mount({ store })

    await openMenuByRowClick(el)
    menuItems(el)[1]!.click() // 重启
    await el.updateComplete
    confirmButton(el)!.click()
    await el.updateComplete
    gate.reject(new Error('program is stopping'))
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    const feedback = el.shadowRoot!.querySelector('.table-feedback')!
    expect(feedback.getAttribute('role')).toBe('alert')
    expect(feedback.getAttribute('data-error')).toBe('true')
    expect(feedback.textContent).toContain('program is stopping')
    el.remove()
  })

  it('marks pending programs and shows the empty state', async () => {
    const el = await mount({ pending: ['web'] })
    expect(el.shadowRoot!.querySelector('.changed-mark')!.textContent).toContain('待应用')
    el.remove()

    const empty = await mount({ programs: [], emptyText: '该应用没有声明任何程序' })
    expect(empty.shadowRoot!.querySelector('.empty-cell')!.textContent).toContain(
      '该应用没有声明任何程序',
    )
    empty.remove()
  })

  // -- refine-webui-visual-actions 4.5 / 4.1: row tail + custom actions -----

  it('weakens the ⋯ by colour, never opacity, and strengthens on hover/focus', () => {
    const cssText = (AkProgramTable.styles as unknown as { cssText: string }).cssText
    // Weakening is a colour value; no translucent glyph (design D5 /
    // webui-visual-system: 弱化不靠透明度).
    expect(cssText).not.toMatch(/\.row-actions\s*\{[^}]*opacity/)
    expect(cssText).not.toMatch(/\.op-trigger\s*\{[^}]*opacity/)
    // Default foreground is the dim step…
    expect(cssText).toMatch(/\.op-trigger\s*\{[^}]*color:\s*var\(--ak-text-dim\)/)
    // …and row hover / keyboard focus strengthen it to the regular text step.
    expect(cssText).toMatch(/tbody tr:hover \.op-trigger,[\s\S]{0,80}color:\s*var\(--ak-text\)/)
    expect(cssText).toMatch(/tbody tr:focus-within \.op-trigger[\s\S]{0,80}color:\s*var\(--ak-text\)/)
    // The action column width is reserved in both states → no column shift.
    expect(cssText).toMatch(/th\.ops,[\s\S]{0,40}td\.ops\s*\{[^}]*width:\s*56px/)
  })

  it('keeps the ⋯ menu for a stopping program that declares custom actions', async () => {
    const { store } = stubStore()
    const el = await mount({
      store,
      programs: [
        program('web', {
          state: 'stopping',
          actions: [
            { name: 'migrate', command: 'db migrate', timeout: 30 },
            { name: 'rebuild', command: 'make', timeout: 5 },
          ],
        }),
      ],
    })
    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('td.ops .op-trigger')!
    expect(trigger).not.toBeNull()
    trigger.click()
    await el.updateComplete
    expect(menuItems(el).map((b) => b.dataset.kind)).toEqual(['action', 'action'])
    expect(menuItems(el).map((b) => b.dataset.action)).toEqual(['migrate', 'rebuild'])
    el.remove()
  })

  it('right-clicking a stopping row with custom actions opens the menu', async () => {
    const { store } = stubStore()
    const el = await mount({
      store,
      programs: [
        program('web', {
          state: 'stopping',
          actions: [{ name: 'rebuild', command: 'make', timeout: 5 }],
        }),
      ],
    })
    const { prevented } = await openMenuByRowClick(el)
    expect(prevented).toBe(true)
    expect(menuEl(el).isOpen).toBe(true)
    el.remove()
  })

  // -- refine-webui-visual-actions 5.3: no per-state row tinting ------------

  it('never tags a row with a status background class (badge + fatal marker only)', async () => {
    const el = await mount({
      programs: [
        program('sick', { state: 'fatal', fatal_reason: 'restart budget exhausted' }),
        program('waiting', { state: 'backoff', restart_backoff: 5 }),
        program('busy', { state: 'running' }),
        program('done', { state: 'exited' }),
      ],
    })
    const rows = [...el.shadowRoot!.querySelectorAll('tbody tr[data-program]')]
    expect(rows).toHaveLength(4)
    for (const row of rows) {
      // Rows carry identity/data hooks only — no state-derived class names.
      expect(row.getAttribute('class')).toBeNull()
      expect([...row.classList]).toEqual([])
    }
    // State stays a data attribute (CSS/test hook), never a background class.
    expect(rows.map((r) => r.getAttribute('data-status'))).toEqual([
      'fatal',
      'backoff',
      'running',
      'exited',
    ])
    el.remove()
  })

  it('paints no state background on any row', () => {
    const cssText = (AkProgramTable.styles as unknown as { cssText: string }).cssText
    // No row-background rule keyed on status or on the fatal flag.
    expect(cssText).not.toMatch(/tr\[data-status=[^\]]*\]\s*\{[^}]*background/)
    expect(cssText).not.toMatch(/tr\[data-fatal[^\]]*\]\s*\{[^}]*background/)
    // The fatal marker is a leading inset shadow on the first cell only.
    expect(cssText).toMatch(/tr\[data-fatal='true'\] td:first-child\s*\{[^}]*inset 3px 0 0/)
  })

  // -- webui-navigation-density-and-theme 1.2 / 2.1 / 2.2 ------------------

  it('uses one fixed column grid in both modes, read from the shared tokens', async () => {
    const cols = (el: AkProgramTable): [string | null, string | null][] => [
      ...el.shadowRoot!.querySelectorAll('colgroup col'),
    ].map((c) => [c.getAttribute('data-col'), c.getAttribute('style')])

    const flat = await mount()
    const card = await mount({ card: true })
    // A card body and a plain table resolve the same widths: every card on
    // the overview shares one column grid (webui-visual-system).
    expect(cols(card)).toEqual(cols(flat))
    expect(cols(flat)).toHaveLength(9)
    // The name column absorbs the leftover width; the rest carry fixed tokens.
    expect(cols(flat)[0]).toEqual(['name', null])
    expect(cols(flat)[1]).toEqual(['status', 'width: var(--ak-col-status)'])
    expect(cols(flat).slice(2).map(([, s]) => s)).toEqual([
      'width: var(--ak-col-count)',
      'width: var(--ak-col-uptime)',
      'width: var(--ak-col-cpu)',
      'width: var(--ak-col-mem)',
      'width: var(--ak-col-rate)',
      'width: var(--ak-col-rate)',
      'width: var(--ak-col-ops)',
    ])

    const cssText = (AkProgramTable.styles as unknown as { cssText: string }).cssText
    // Fixed layout is what makes the boundaries content-independent.
    expect(cssText).toMatch(/table\s*\{[^}]*table-layout:\s*fixed/)
    expect(cssText).toMatch(/table\s*\{[^}]*min-width:\s*var\(--ak-table-min/)
    flat.remove()
    card.remove()
  })

  it('caps the status column and wraps/clamps a long reason with the full title', async () => {
    const long = `start failed over and over: ${'x'.repeat(180)}`
    const el = await mount({
      programs: [program('sick', { state: 'fatal', fatal_reason: long })],
    })
    const note = el.shadowRoot!.querySelector('.status .note')!
    expect(note).not.toBeNull()
    // The full reason stays reachable via the hover title even when clamped.
    expect(note.getAttribute('title')).toBe(long)
    expect(note.textContent).toBe(long)

    const cssText = (AkProgramTable.styles as unknown as { cssText: string }).cssText
    expect(cssText).toMatch(/\.status\s*\{[^}]*max-width:\s*var\(--ak-col-status\)/)
    expect(cssText).toMatch(/\.status \.note[^}]*\{[^}]*-webkit-line-clamp:\s*2/)
    expect(cssText).toMatch(/\.status \.note[^}]*\{[^}]*overflow-wrap:\s*anywhere/)
    el.remove()
  })

  it('keeps names single-line and ellipsised (no regression)', () => {
    const cssText = (AkProgramTable.styles as unknown as { cssText: string }).cssText
    // Names never wrap and never push a neighbouring column
    // (webui-visual-system: 长文本与溢出).
    expect(cssText).toMatch(
      /\.name-cell a\s*\{[^}]*overflow:\s*hidden[^}]*text-overflow:\s*ellipsis[^}]*white-space:\s*nowrap/,
    )
    expect(cssText).toMatch(/\.name-cell a\s*\{[^}]*max-width:\s*32ch/)
  })
})
