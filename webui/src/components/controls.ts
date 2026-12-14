/**
 * Console-drawn form controls (webui-visual-system: 控件外观统一).
 *
 * The browser default look — a native drop-down arrow, a system-blue
 * checkbox — belongs to the OS, not to this console, and changes colour with
 * it. These three elements replace it while keeping native semantics: 32px
 * control height, colours from the theme tokens, the same focus ring as every
 * other control, and keyboard/ARIA behaviour equivalent to the element they
 * stand in for.
 *
 * - `ak-select` — a button + `role="listbox"` popup (`aria-haspopup`,
 *   `aria-expanded`, `aria-selected`); ArrowUp/ArrowDown/Home/End move,
 *   Enter/Space select, Esc closes and returns focus.
 * - `ak-checkbox` — a real `<input type="checkbox">` with `appearance: none`
 *   and a self-drawn box + inline SVG tick, so the native control and its
 *   Space toggle stay intact while the pixels come from the tokens.
 * - `ak-segmented` — a `role="radiogroup"` of `role="radio"` buttons with a
 *   roving tabindex (ArrowLeft/Right move and select).
 *
 * `ak-select` and `ak-segmented` re-emit a bubbling, composed `change`
 * event; read the new value from the element's `value` property.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, query, state } from 'lit/decorators.js'
import { icon } from './icons.js'

export interface ControlOption {
  value: string
  label: string
}

const CONTROL_CSS = css`
  :host {
    display: inline-flex;
    align-items: center;
    min-width: 0;
  }
  .control {
    display: inline-flex;
    align-items: center;
    gap: var(--ak-space-2);
    height: var(--ak-control-h);
    box-sizing: border-box;
    padding: 0 var(--ak-space-2);
    border: 1px solid var(--ak-border);
    border-radius: var(--ak-radius-sm);
    background: var(--ak-surface-2);
    color: var(--ak-text);
    font: inherit;
    font-size: var(--ak-fs-sm);
    white-space: nowrap;
    cursor: pointer;
  }
  .control:hover:not(:disabled) {
    border-color: var(--ak-border-strong);
    color: var(--ak-text-bright);
  }
  .control:focus-visible {
    outline: var(--ak-focus-ring);
    outline-offset: 2px;
  }
  .control:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .label {
    color: var(--ak-text-dim);
    font-size: var(--ak-fs-sm);
    white-space: nowrap;
  }
`

/** A console-drawn drop-down: button + listbox, native keyboard parity. */
@customElement('ak-select')
export class AkSelect extends LitElement {
  /** Accessible name of the control (always rendered, never only the value). */
  @property() label = ''
  /** Visible text before the control (optional; the label stays the a11y name). */
  @property() caption = ''
  @property({ type: Array }) options: ControlOption[] = []
  @property() value = ''
  @property({ type: Boolean }) disabled = false

  @state() private open = false
  /** Index into `options` of the keyboard-highlighted row. */
  @state() private active = -1

  @query('.control') private trigger!: HTMLButtonElement

  private detachOutside: (() => void) | null = null

  static styles = [
    CONTROL_CSS,
    css`
      :host {
        position: relative;
        display: inline-flex;
        align-items: center;
        gap: var(--ak-space-2);
      }
      .value {
        color: var(--ak-text);
      }
      .caret {
        display: inline-flex;
        color: var(--ak-text-dim);
      }
      .options {
        position: absolute;
        top: calc(100% + 4px);
        left: 0;
        z-index: 30;
        min-width: 100%;
        margin: 0;
        padding: var(--ak-space-1);
        list-style: none;
        background: var(--ak-surface);
        border: 1px solid var(--ak-border-strong);
        border-radius: var(--ak-radius-md);
        box-shadow: var(--ak-shadow-2);
      }
      .option {
        display: flex;
        align-items: center;
        gap: var(--ak-space-2);
        height: var(--ak-control-h);
        padding: 0 var(--ak-space-2);
        border-radius: var(--ak-radius-sm);
        color: var(--ak-text);
        font-size: var(--ak-fs-sm);
        white-space: nowrap;
        cursor: pointer;
      }
      .option[data-active='true'] {
        background: var(--ak-surface-3);
      }
      .option[aria-selected='true'] {
        color: var(--ak-accent-hover);
        font-weight: 600;
      }
      .option .check {
        display: inline-flex;
        margin-left: auto;
        color: var(--ak-accent-hover);
      }
    `,
  ]

  private get selected(): ControlOption | undefined {
    return this.options.find((o) => o.value === this.value)
  }

  private commit(value: string): void {
    if (value === this.value) {
      this.close()
      return
    }
    this.value = value
    this.close()
    // Same event a native <select> fires, so a surface keeps one handler.
    this.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
  }

  private openMenu(): void {
    if (this.disabled || this.open) return
    this.active = Math.max(0, this.options.findIndex((o) => o.value === this.value))
    this.open = true
    this.attachOutside()
  }

  private close(focusTrigger = false): void {
    if (!this.open) return
    this.open = false
    this.detachOutside?.()
    this.detachOutside = null
    if (focusTrigger) this.trigger?.focus()
  }

  private attachOutside(): void {
    const onPointerDown = (e: PointerEvent): void => {
      if (!e.composedPath().includes(this)) this.close()
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    this.detachOutside = () => document.removeEventListener('pointerdown', onPointerDown, true)
  }

  disconnectedCallback(): void {
    this.detachOutside?.()
    this.detachOutside = null
    super.disconnectedCallback()
  }

  private move(delta: number): void {
    const total = this.options.length
    if (total === 0) return
    this.active = (this.active + delta + total) % total
  }

  private onTriggerKeydown = (e: KeyboardEvent): void => {
    switch (e.key) {
      case 'ArrowDown':
      case 'ArrowUp':
        e.preventDefault()
        if (!this.open) {
          this.openMenu()
          return
        }
        this.move(e.key === 'ArrowDown' ? 1 : -1)
        return
      case 'Enter':
      case ' ':
        e.preventDefault()
        if (!this.open) {
          this.openMenu()
          return
        }
        {
          const option = this.options[this.active]
          if (option) this.commit(option.value)
        }
        return
      case 'Home':
      case 'End':
        if (!this.open) return
        e.preventDefault()
        this.active = e.key === 'Home' ? 0 : this.options.length - 1
        return
      case 'Escape':
        if (!this.open) return
        e.preventDefault()
        this.close(true)
        return
      case 'Tab':
        this.close()
        return
      default:
        break
    }
  }

  render() {
    const selected = this.selected
    return html`
      ${this.caption ? html`<span class="label">${this.caption}</span>` : nothing}
      <button
        class="control"
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded=${String(this.open)}
        aria-label=${this.label}
        ?disabled=${this.disabled}
        @click=${() => (this.open ? this.close(true) : this.openMenu())}
        @keydown=${this.onTriggerKeydown}
      >
        <span class="value">${selected?.label ?? ''}</span>
        <span class="caret" aria-hidden="true">${icon('chevron-down', 12)}</span>
      </button>
      ${this.open
        ? html`<ul class="options" role="listbox" aria-label=${this.label}>
            ${this.options.map(
              (o, i) => html`<li
                class="option"
                role="option"
                data-value=${o.value}
                data-active=${String(i === this.active)}
                aria-selected=${String(o.value === this.value)}
                @pointerenter=${() => (this.active = i)}
                @click=${() => this.commit(o.value)}
              >
                <span>${o.label}</span>
                ${o.value === this.value
                  ? html`<span class="check" aria-hidden="true">${icon('check', 12)}</span>`
                  : nothing}
              </li>`,
            )}
          </ul>`
        : nothing}
    `
  }
}

/**
 * Console-drawn checkbox: a native input (so Space, form semantics and the
 * accessible name are the platform's) with the pixels drawn from tokens.
 */
@customElement('ak-checkbox')
export class AkCheckbox extends LitElement {
  @property({ type: Boolean }) checked = false
  /** Visible text; when empty the control needs its own `aria-label`. */
  @property() label = ''
  @property() ariaLabel = ''
  @property({ type: Boolean }) disabled = false

  static styles = [
    CONTROL_CSS,
    css`
      .wrapper {
        display: inline-flex;
        align-items: center;
        gap: var(--ak-space-2);
        height: var(--ak-control-h);
        color: var(--ak-text-dim);
        font-size: var(--ak-fs-sm);
        white-space: nowrap;
        cursor: pointer;
        user-select: none;
      }
      input {
        /* The platform's own control is replaced (webui-visual-system: 控件
           外观统一): no system blue in either theme. */
        appearance: none;
        -webkit-appearance: none;
        flex: 0 0 auto;
        margin: 0;
        width: 16px;
        height: 16px;
        box-sizing: border-box;
        display: inline-grid;
        place-items: center;
        border: 1px solid var(--ak-border-strong);
        border-radius: var(--ak-radius-sm);
        background: var(--ak-surface-2);
        color: var(--ak-accent-ink, #fff);
        cursor: pointer;
      }
      input:hover:not(:disabled) {
        border-color: var(--ak-accent);
      }
      input:checked {
        border-color: var(--ak-accent-strong);
        background-color: var(--ak-accent-strong);
      }
      input:focus-visible {
        outline: var(--ak-focus-ring);
        outline-offset: 2px;
      }
      input:disabled {
        opacity: 0.55;
        cursor: default;
      }
      /* The tick is an inline SVG child, hidden until the box is checked. */
      input > .tick {
        display: none;
      }
      input:checked > .tick {
        display: inline-flex;
      }
    `,
  ]

  private onChange = (e: Event): void => {
    this.checked = (e.target as HTMLInputElement).checked
    // The native `change` is not composed, so it cannot leave this shadow
    // root: re-raise it composed for the surface that owns the control.
    this.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
  }

  render() {
    return html`<label class="wrapper">
      <input
        type="checkbox"
        .checked=${this.checked}
        ?disabled=${this.disabled}
        aria-label=${this.label ? nothing : this.ariaLabel}
        @change=${this.onChange}
      />
      <span class="tick" aria-hidden="true">${icon('check', 12)}</span>
      ${this.label ? html`<span class="text">${this.label}</span>` : nothing}
    </label>`
  }
}

/**
 * Console-drawn segmented control (`role="radiogroup"`): one option is
 * selected and ArrowLeft/ArrowRight move the selection, like a radio group.
 */
@customElement('ak-segmented')
export class AkSegmented extends LitElement {
  @property() label = ''
  @property({ type: Array }) options: ControlOption[] = []
  @property() value = ''

  static styles = [
    CONTROL_CSS,
    css`
      .group {
        display: inline-flex;
        height: var(--ak-control-h);
        box-sizing: border-box;
        border: 1px solid var(--ak-border);
        border-radius: var(--ak-radius-sm);
        overflow: hidden;
      }
      .option {
        height: 100%;
        padding: 0 var(--ak-space-3);
        box-sizing: border-box;
        border: none;
        background: transparent;
        color: var(--ak-text-dim);
        font: inherit;
        font-size: var(--ak-fs-sm);
        line-height: 1;
        white-space: nowrap;
        cursor: pointer;
      }
      .option:hover {
        color: var(--ak-text);
      }
      .option[aria-checked='true'] {
        background: var(--ak-accent-soft);
        color: var(--ak-accent-hover);
        font-weight: 600;
      }
      .option:focus-visible {
        outline: var(--ak-focus-ring);
        outline-offset: -2px;
      }
    `,
  ]

  private commit(value: string, focus = false): void {
    if (value === this.value) return
    this.value = value
    this.dispatchEvent(new Event('change', { bubbles: true, composed: true }))
    if (focus) {
      void this.updateComplete.then(() => {
        this.renderRoot
          .querySelector<HTMLButtonElement>(`.option[data-value="${value}"]`)
          ?.focus()
      })
    }
  }

  private onKeydown = (e: KeyboardEvent): void => {
    const index = this.options.findIndex((o) => o.value === this.value)
    const total = this.options.length
    if (total === 0) return
    if (e.key === 'ArrowRight' || e.key === 'ArrowDown') {
      e.preventDefault()
      const next = this.options[(index + 1 + total) % total]
      if (next) this.commit(next.value, true)
    } else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') {
      e.preventDefault()
      const prev = this.options[(index - 1 + total) % total]
      if (prev) this.commit(prev.value, true)
    }
  }

  render() {
    return html`<div class="group" role="radiogroup" aria-label=${this.label} @keydown=${this.onKeydown}>
      ${this.options.map(
        (o) => html`<button
          class="option"
          type="button"
          role="radio"
          data-value=${o.value}
          aria-checked=${String(o.value === this.value)}
          tabindex=${o.value === this.value ? 0 : -1}
          @click=${() => this.commit(o.value)}
        >
          ${o.label}
        </button>`,
      )}
    </div>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-select': AkSelect
    'ak-checkbox': AkCheckbox
    'ak-segmented': AkSegmented
  }
}
