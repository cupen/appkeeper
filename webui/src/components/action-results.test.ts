// @vitest-environment happy-dom
//
// refine-webui-visual-actions 3.2: the global custom-action result panel.
// Renders 程序.动作, the exit result (success / failed / timeout), the
// elapsed time and the output tail (mono, copyable), and closes one card at
// a time. A 409 shows as a one-line hint, never a card.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import './action-results.js'
import { AkActionResults, outcomeLabel } from './action-results.js'
import type { ActionOutcome, ConsoleStore } from '../lib/store.js'

/** Minimal reactive store: enough for ConsoleController + the panel. */
class FakeActionStore {
  actionOutcomes: ActionOutcome[] = []
  actionHint: string | null = null
  runningActionList: { program: string; action: string }[] = []
  private listeners = new Set<() => void>()

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => this.listeners.delete(listener)
  }

  start(): void {}

  dismissActionOutcome = vi.fn((id: number) => {
    this.actionOutcomes = this.actionOutcomes.filter((o) => o.id !== id)
    this.emit()
  })

  dismissActionHint = vi.fn(() => {
    this.actionHint = null
    this.emit()
  })

  emit(): void {
    for (const l of this.listeners) l()
  }
}

function outcome(overrides: Partial<ActionOutcome> = {}): ActionOutcome {
  return {
    id: 1,
    program: 'web',
    action: 'rebuild',
    status: 'ok',
    exitCode: 0,
    durationMs: 1234,
    output: 'built ok\n',
    error: null,
    ...overrides,
  }
}

describe('ak-action-results', () => {
  let el: AkActionResults
  let store: FakeActionStore

  beforeEach(async () => {
    localStorage.clear()
    store = new FakeActionStore()
    el = document.createElement('ak-action-results') as AkActionResults
    el.store = store as unknown as ConsoleStore
    document.body.appendChild(el)
    await el.updateComplete
  })

  afterEach(() => {
    el.remove()
    vi.restoreAllMocks()
  })

  it('renders success, failure and timeout with duration and output tail', async () => {
    store.actionOutcomes = [
      outcome(),
      outcome({ id: 2, action: 'migrate', status: 'failed', exitCode: 3, output: 'boom\n' }),
      outcome({ id: 3, action: 'slow', status: 'timeout', exitCode: null, output: '…\n' }),
    ]
    store.emit()
    await el.updateComplete

    const cards = [...el.shadowRoot!.querySelectorAll('.card')]
    expect(cards).toHaveLength(3)
    expect(cards.map((c) => c.getAttribute('data-status'))).toEqual([
      'ok',
      'failed',
      'timeout',
    ])
    const text = el.shadowRoot!.textContent!
    expect(text).toContain('web.rebuild')
    expect(text).toContain('成功')
    expect(text).toContain('耗时 1.2s')
    expect(text).toContain('web.migrate')
    expect(text).toContain('失败（退出码 3）')
    expect(text).toContain('web.slow')
    expect(text).toContain('超时')
    // Output tail is a mono block the user can select.
    const output = cards[0]!.querySelector('pre.output')!
    expect(output.textContent).toContain('built ok')
    const cssText = (AkActionResults.styles as unknown as { cssText: string }).cssText
    expect(cssText).toMatch(/\.output\s*\{[^}]*font-family:\s*var\(--ak-font-mono\)/)
    expect(cssText).toMatch(/\.output\s*\{[^}]*user-select:\s*text/)
  })

  it('closes one card at a time', async () => {
    store.actionOutcomes = [outcome(), outcome({ id: 2, action: 'migrate' })]
    store.emit()
    await el.updateComplete

    el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.card .close')[0]!.click()
    await el.updateComplete
    expect(store.dismissActionOutcome).toHaveBeenCalledWith(1)
    expect(el.shadowRoot!.querySelectorAll('.card')).toHaveLength(1)
    expect(el.shadowRoot!.textContent).toContain('web.migrate')
    expect(el.shadowRoot!.textContent).not.toContain('web.rebuild')
  })

  it('copies the output tail from the card', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    })
    store.actionOutcomes = [outcome()]
    store.emit()
    await el.updateComplete

    el.shadowRoot!.querySelector<HTMLButtonElement>('.copy')!.click()
    await new Promise((r) => setTimeout(r, 0))
    await el.updateComplete
    expect(writeText).toHaveBeenCalledWith('built ok\n')
    expect(el.shadowRoot!.querySelector('.copy')!.textContent).toContain('已复制')
  })

  it('shows a request failure as just the reason, without duration or output', async () => {
    store.actionOutcomes = [
      outcome({
        status: 'error',
        exitCode: null,
        durationMs: 0,
        output: '',
        error: '未知程序: web',
      }),
    ]
    store.emit()
    await el.updateComplete

    const card = el.shadowRoot!.querySelector('.card')!
    expect(card.textContent).toContain('失败：未知程序: web')
    expect(card.textContent).not.toContain('耗时')
    expect(card.textContent).not.toContain('无输出')
    expect(card.querySelector('pre.output')).toBeNull()
    // Nothing ran, so there is nothing to copy; the card is still closable.
    expect(card.querySelector('.copy')).toBeNull()
    expect(card.querySelector('.close')).not.toBeNull()
  })

  it('shows one line per running action while the request is in flight', async () => {
    store.runningActionList = [
      { program: 'web', action: 'rebuild' },
      { program: 'api', action: 'lint' },
    ]
    store.emit()
    await el.updateComplete

    const lines = [...el.shadowRoot!.querySelectorAll('.running')]
    expect(lines).toHaveLength(2)
    expect(lines.every((l) => l.getAttribute('role') === 'status')).toBe(true)
    expect(lines[0]!.textContent).toContain('正在执行 web.rebuild…')
    expect(lines[1]!.textContent).toContain('正在执行 api.lint…')
  })

  it('shows a 409 as one dismissible line instead of a card', async () => {
    store.actionHint = '动作 web.rebuild 已在运行，未重复执行'
    store.emit()
    await el.updateComplete

    expect(el.shadowRoot!.querySelectorAll('.card')).toHaveLength(0)
    const hint = el.shadowRoot!.querySelector('.hint')!
    expect(hint.getAttribute('role')).toBe('status')
    expect(hint.textContent).toContain('已在运行')
    hint.querySelector<HTMLButtonElement>('button')!.click()
    await el.updateComplete
    expect(store.dismissActionHint).toHaveBeenCalled()
    expect(el.shadowRoot!.querySelector('.hint')).toBeNull()
  })

  it('labels every outcome word without an empty exit result', () => {
    expect(outcomeLabel(outcome())).toBe('成功')
    expect(outcomeLabel(outcome({ status: 'failed', exitCode: 2 }))).toBe('失败（退出码 2）')
    expect(outcomeLabel(outcome({ status: 'failed', exitCode: null }))).toBe(
      '失败（未正常退出）',
    )
    expect(outcomeLabel(outcome({ status: 'timeout' }))).toBe('超时')
    expect(outcomeLabel(outcome({ status: 'error', error: 'unknown program' }))).toBe(
      '失败：unknown program',
    )
  })
})
