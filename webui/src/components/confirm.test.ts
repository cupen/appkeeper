// @vitest-environment happy-dom
//
// webui-navigation-density-and-theme 5.1: the shared `ak-confirm` layer —
// Esc and cancel send nothing and hand focus back to the trigger; confirm
// reports the request it was opened with (design D5).

import { afterEach, describe, expect, it } from 'vitest'
import './confirm.js'
import type { AkConfirm, ConfirmOutcomeDetail, ConfirmRequest } from './confirm.js'

const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

describe('ak-confirm shared confirmation layer (design D5)', () => {
  afterEach(() => {
    document.body.innerHTML = ''
  })

  function mount(): { el: AkConfirm; trigger: HTMLButtonElement } {
    const trigger = document.createElement('button')
    trigger.textContent = 'apply'
    document.body.appendChild(trigger)
    const el = document.createElement('ak-confirm') as AkConfirm
    document.body.appendChild(el)
    return { el, trigger }
  }

  const request: ConfirmRequest = {
    kind: 'apply',
    title: '应用全部待应用变更？',
    details: ['范围：全部应用（2 项待应用）', '--restart 状态：关'],
    confirmLabel: '应用全部',
    x: 24,
    y: 48,
  }

  it('renders the request text and buttons and focuses the confirm button', async () => {
    const { el, trigger } = mount()
    el.open({ ...request, trigger })
    await el.updateComplete
    await tick()

    const layer = el.shadowRoot!
    expect(layer.querySelector('.overlay')!.getAttribute('role')).toBe('alertdialog')
    expect(layer.querySelector('.confirm-text')!.textContent).toContain('应用全部待应用变更')
    expect(layer.textContent).toContain('范围：全部应用')
    expect(layer.textContent).toContain('--restart 状态：关')
    expect(layer.querySelector('.confirm-action')!.textContent!.trim()).toBe('应用全部')
    expect(layer.querySelector('.confirm-cancel')!.textContent!.trim()).toBe('取消')
    expect(layer.querySelector('.confirm-action')!.getAttribute('data-tone')).toBe('accent')
    expect(el.shadowRoot!.activeElement).toBe(layer.querySelector('.confirm-action'))
    expect(el.isOpen).toBe(true)
  })

  it('cancel resolves as ak-cancel, closes and returns focus to the trigger', async () => {
    const { el, trigger } = mount()
    const outcomes: ConfirmOutcomeDetail[] = []
    el.addEventListener('ak-cancel', (e) => outcomes.push((e as CustomEvent<ConfirmOutcomeDetail>).detail))
    el.open({ ...request, trigger })
    await el.updateComplete
    await tick()

    el.shadowRoot!.querySelector<HTMLButtonElement>('.confirm-cancel')!.click()
    await tick()

    expect(outcomes).toHaveLength(1)
    expect(outcomes[0]!.request.kind).toBe('apply')
    expect(el.isOpen).toBe(false)
    expect(el.shadowRoot!.querySelector('.overlay')).toBeNull()
    expect(document.activeElement).toBe(trigger)
  })

  it('Esc resolves as a cancel with no side effects and returns focus', async () => {
    const { el, trigger } = mount()
    let confirmed = 0
    let cancelled = 0
    el.addEventListener('ak-confirm', () => confirmed++)
    el.addEventListener('ak-cancel', () => cancelled++)
    el.open({ ...request, trigger })
    await el.updateComplete
    await tick()

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await tick()

    expect(confirmed).toBe(0)
    expect(cancelled).toBe(1)
    expect(el.isOpen).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })

  it('confirm resolves as ak-confirm carrying the request, then closes', async () => {
    const { el, trigger } = mount()
    const outcomes: ConfirmOutcomeDetail[] = []
    el.addEventListener('ak-confirm', (e) => outcomes.push((e as CustomEvent<ConfirmOutcomeDetail>).detail))
    el.open({ ...request, tone: 'danger', trigger })
    await el.updateComplete
    await tick()
    expect(el.shadowRoot!.querySelector('.confirm-action')!.getAttribute('data-tone')).toBe('danger')

    el.shadowRoot!.querySelector<HTMLButtonElement>('.confirm-action')!.click()
    await tick()

    expect(outcomes).toHaveLength(1)
    expect(outcomes[0]!.request.title).toBe('应用全部待应用变更？')
    expect(el.isOpen).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })
})
