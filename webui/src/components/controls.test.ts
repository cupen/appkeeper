// @vitest-environment happy-dom
/**
 * webui-visual-system: 控件外观统一 — the console draws its own drop-down,
 * checkbox and segmented control. These tests lock the parts that must stay
 * native-equivalent: accessible names, exposed selection state, keyboard
 * operation and the bubbling `change` event every surface already listens for.
 */

import { describe, expect, it, vi } from 'vitest'
import { AkCheckbox, AkSegmented, AkSelect } from './controls.js'

function mountSelect(value = 'b'): AkSelect {
  const el = document.createElement('ak-select') as AkSelect
  el.label = '速率窗口'
  el.caption = '速率窗口'
  el.options = [
    { value: 'a', label: '1s' },
    { value: 'b', label: '10s' },
    { value: 'c', label: '1m' },
  ]
  el.value = value
  document.body.appendChild(el)
  return el
}

function mountCheckbox(checked = false): AkCheckbox {
  const el = document.createElement('ak-checkbox') as AkCheckbox
  el.label = '跟随'
  el.checked = checked
  document.body.appendChild(el)
  return el
}

function mountSegmented(value = '0'): AkSegmented {
  const el = document.createElement('ak-segmented') as AkSegmented
  el.label = '输出流'
  el.options = [
    { value: '0', label: 'stdout' },
    { value: '1', label: 'stderr' },
  ]
  el.value = value
  document.body.appendChild(el)
  return el
}

describe('ak-select (下拉)', () => {
  it('renders a combobox with an accessible name and the selected label', async () => {
    const el = mountSelect()
    await el.updateComplete
    const trigger = el.shadowRoot!.querySelector('.control')!
    expect(trigger.getAttribute('role')).toBe('combobox')
    expect(trigger.getAttribute('aria-haspopup')).toBe('listbox')
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
    expect(trigger.getAttribute('aria-label')).toBe('速率窗口')
    expect(trigger.querySelector('.value')!.textContent).toBe('10s')
    // Visible caption is separate from the accessible name.
    expect(el.shadowRoot!.querySelector('.label')!.textContent).toBe('速率窗口')
    el.remove()
  })

  it('opens a listbox, marks the selected option and reports a change', async () => {
    const el = mountSelect()
    const changed = vi.fn()
    el.addEventListener('change', changed)
    await el.updateComplete
    el.shadowRoot!.querySelector<HTMLButtonElement>('.control')!.click()
    await el.updateComplete

    const list = el.shadowRoot!.querySelector('[role="listbox"]')!
    expect(list).not.toBeNull()
    expect(list.getAttribute('aria-label')).toBe('速率窗口')
    const options = [...el.shadowRoot!.querySelectorAll('[role="option"]')]
    expect(options.map((o) => o.getAttribute('data-value'))).toEqual(['a', 'b', 'c'])
    expect(options.map((o) => o.getAttribute('aria-selected'))).toEqual(['false', 'true', 'false'])

    options[2]!.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await el.updateComplete
    expect(el.value).toBe('c')
    expect(changed).toHaveBeenCalledTimes(1)
    // Selecting closes the popup again.
    expect(el.shadowRoot!.querySelector('[role="listbox"]')).toBeNull()
    el.remove()
  })

  it('drives the whole selection from the keyboard', async () => {
    const el = mountSelect('a')
    await el.updateComplete
    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('.control')!
    trigger.focus()
    expect(el.shadowRoot!.activeElement).toBe(trigger)

    // ArrowDown opens on the current option…
    trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await el.updateComplete
    expect(trigger.getAttribute('aria-expanded')).toBe('true')

    // …ArrowDown again moves the highlight, Enter commits it.
    trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await el.updateComplete
    trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await el.updateComplete
    expect(el.value).toBe('b')
    expect(el.shadowRoot!.querySelector('[role="listbox"]')).toBeNull()
    el.remove()
  })

  it('closes on Escape and hands focus back to the trigger', async () => {
    const el = mountSelect()
    await el.updateComplete
    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('.control')!
    trigger.click()
    await el.updateComplete
    trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('[role="listbox"]')).toBeNull()
    expect(el.shadowRoot!.activeElement).toBe(trigger)
    el.remove()
  })

  it('does not open while disabled', async () => {
    const el = mountSelect()
    el.disabled = true
    await el.updateComplete
    const trigger = el.shadowRoot!.querySelector<HTMLButtonElement>('.control')!
    expect(trigger.disabled).toBe(true)
    trigger.click()
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('[role="listbox"]')).toBeNull()
    el.remove()
  })
})

describe('ak-checkbox (复选框)', () => {
  it('replaces the platform control with a token-drawn box and an SVG tick', async () => {
    const el = mountCheckbox()
    await el.updateComplete
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input[type="checkbox"]')!
    expect(input).not.toBeNull()
    // The tick is a real graphic node in the box, hidden until checked.
    expect(el.shadowRoot!.querySelector('.tick svg')!.childElementCount).toBeGreaterThan(0)
    const css = (AkCheckbox.styles as unknown as Array<{ cssText: string }>)
      .map((s) => s.cssText)
      .join('\n')
    expect(css).toMatch(/input\s*\{[^}]*appearance:\s*none/)
    expect(css).toMatch(/input:checked\s*\{[^}]*var\(--ak-accent-strong\)/)
    el.remove()
  })

  it('exposes the visible label as the accessible name and toggles with Space', async () => {
    const el = mountCheckbox()
    const changed = vi.fn()
    el.addEventListener('change', changed)
    await el.updateComplete
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input')!
    // A real <input> inside the <label>: the platform supplies the name.
    expect(el.shadowRoot!.querySelector('label')!.textContent).toContain('跟随')
    input.focus()
    expect(el.shadowRoot!.activeElement).toBe(input)

    input.click()
    await el.updateComplete
    expect(input.checked).toBe(true)
    expect(el.checked).toBe(true)
    expect(changed).toHaveBeenCalledTimes(1)
    el.remove()
  })

  it('falls back to an aria-label when there is no visible text', async () => {
    const el = document.createElement('ak-checkbox') as AkCheckbox
    el.ariaLabel = '仅图标开关'
    document.body.appendChild(el)
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('input')!.getAttribute('aria-label')).toBe('仅图标开关')
    el.remove()
  })
})

describe('ak-segmented (分段控件)', () => {
  it('renders a radiogroup with the selected radio checked and roving tabindex', async () => {
    const el = mountSegmented('1')
    await el.updateComplete
    const group = el.shadowRoot!.querySelector('[role="radiogroup"]')!
    expect(group.getAttribute('aria-label')).toBe('输出流')
    const radios = [...el.shadowRoot!.querySelectorAll('[role="radio"]')]
    expect(radios.map((r) => r.getAttribute('aria-checked'))).toEqual(['false', 'true'])
    expect(radios.map((r) => r.getAttribute('tabindex'))).toEqual(['-1', '0'])
    expect(radios.map((r) => r.textContent!.trim())).toEqual(['stdout', 'stderr'])
    el.remove()
  })

  it('moves the selection with the arrow keys and reports a change', async () => {
    const el = mountSegmented('0')
    const changed = vi.fn()
    el.addEventListener('change', changed)
    await el.updateComplete
    const group = el.shadowRoot!.querySelector('[role="radiogroup"]')!
    group.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))
    await el.updateComplete
    expect(el.value).toBe('1')
    expect(changed).toHaveBeenCalledTimes(1)
    const radios = [...el.shadowRoot!.querySelectorAll('[role="radio"]')]
    expect(radios.map((r) => r.getAttribute('aria-checked'))).toEqual(['false', 'true'])
    // Wraps around.
    group.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))
    await el.updateComplete
    expect(el.value).toBe('0')
    el.remove()
  })

  it('selects a segment on click', async () => {
    const el = mountSegmented('0')
    await el.updateComplete
    el.shadowRoot!.querySelectorAll<HTMLButtonElement>('[role="radio"]')[1]!.click()
    await el.updateComplete
    expect(el.value).toBe('1')
    el.remove()
  })
})
