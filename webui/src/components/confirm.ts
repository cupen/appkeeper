/**
 * Shared confirmation layer (webui-ui: 确认浮层; design D5).
 *
 * One floating layer serves every destructive or wide-blast action that used
 * to raise a browser-native dialog — the global apply, an app-scoped apply
 * and the removal of an app or standalone program. It reuses
 * `ak-action-menu`'s overlay and confirm-step geometry (fixed layer, anchored
 * at the trigger, clamped into the viewport) so the two surfaces cannot
 * drift, and keeps native dialogs out of the console entirely.
 *
 * The owning surface opens the layer with a request and listens for
 * `ak-confirm`; Esc, the cancel button, a click outside, scroll and resize
 * all resolve as a cancel (`ak-cancel`). Both outcomes close the layer and
 * hand focus back to the trigger element (webui-ui: 焦点在取消后回到触发控件).
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, state } from 'lit/decorators.js'
import { scrollbarStyles } from '../styles/shared.js'

export type ConfirmTone = 'accent' | 'danger' | 'working'

/** What one confirmation step asks and how it is anchored. */
export interface ConfirmRequest {
  /** Opaque discriminator for the owning surface (apply / remove / ...). */
  kind?: string
  /** The question, naming the target plainly. */
  title: string
  /** Supporting lines: scope, `--restart` state, deletion boundary, blockers. */
  details?: readonly string[]
  confirmLabel?: string
  cancelLabel?: string
  tone?: ConfirmTone
  /** Anchor point (the trigger's bottom-left corner). */
  x: number
  y: number
  /** Receives focus back when the layer closes. */
  trigger?: HTMLElement | null
}

export interface ConfirmOutcomeDetail {
  request: ConfirmRequest
}

@customElement('ak-confirm')
export class AkConfirm extends LitElement {
  @state() private request: ConfirmRequest | null = null
  @state() private posX = 0
  @state() private posY = 0

  private trigger: HTMLElement | null = null
  private detachCloseListeners: (() => void) | null = null

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      display: contents;
    }
    .overlay {
      position: fixed;
      z-index: 1000;
      min-width: 220px;
      max-width: min(420px, calc(100vw - 16px));
      box-sizing: border-box;
      padding: var(--ak-space-1);
      background: var(--ak-surface);
      border: 1px solid var(--ak-border-strong, var(--ak-border));
      border-radius: var(--ak-radius-md, 8px);
      box-shadow: var(--ak-shadow-2, 0 10px 32px rgba(0, 0, 0, 0.35));
      font-size: var(--ak-fs-sm);
      color: var(--ak-text);
    }
    .confirm {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-2);
      padding: var(--ak-space-2);
    }
    .confirm-text {
      color: var(--ak-text-bright);
      font-weight: 600;
      line-height: 1.4;
      overflow-wrap: anywhere;
    }
    .confirm-line {
      margin: 0;
      color: var(--ak-text-dim);
      line-height: 1.45;
      overflow-wrap: anywhere;
    }
    .confirm-buttons {
      display: flex;
      gap: var(--ak-space-2);
      margin-top: var(--ak-space-1);
    }
    .confirm-action {
      flex: 1;
      height: var(--ak-control-h);
      box-sizing: border-box;
      border: none;
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-weight: 700;
      color: #fff;
      cursor: pointer;
    }
    /* Tone rides the same status families as the action menu, so both themes
       get their remapped values (design D3 / webui-visual-system). */
    .confirm-action[data-tone='accent'] {
      background: var(--ak-accent-strong);
      color: var(--ak-accent-ink, #fff);
    }
    .confirm-action[data-tone='danger'] {
      background: var(--ak-status-failed);
    }
    .confirm-action[data-tone='working'] {
      background: var(--ak-status-working);
    }
    .confirm-action:hover:not(:disabled) {
      filter: brightness(1.08);
    }
    .confirm-action:disabled {
      opacity: 0.6;
      cursor: default;
    }
    .confirm-cancel {
      height: var(--ak-control-h);
      box-sizing: border-box;
      padding: 0 var(--ak-space-3);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      font: inherit;
      cursor: pointer;
    }
    .confirm-cancel:hover:not(:disabled) {
      border-color: var(--ak-border-strong, var(--ak-border));
      color: var(--ak-text-bright);
    }
    .confirm-action:focus-visible,
    .confirm-cancel:focus-visible {
      outline: var(--ak-focus-ring, 1px solid var(--ak-accent-strong));
      outline-offset: 1px;
    }
  `

  get isOpen(): boolean {
    return this.request !== null
  }

  /**
   * Open the layer for one request. Focus enters the confirm button (the
   * primary action); the trigger receives it back on close.
   */
  open(request: ConfirmRequest): void {
    this.request = request
    this.posX = request.x
    this.posY = request.y
    if (!this.detachCloseListeners) {
      this.trigger = request.trigger ?? (document.activeElement as HTMLElement | null)
      this.attachCloseListeners()
    }
    this.updateComplete.then(() => {
      this.renderRoot.querySelector<HTMLButtonElement>('.confirm-action')?.focus()
    })
  }

  /** Resolve as a cancel (Esc, backdrop, scroll, resize, cancel button). */
  cancel(): void {
    this.settle(false)
  }

  /** Resolve as confirmed (the confirm button). */
  confirm(): void {
    this.settle(true)
  }

  private settle(confirmed: boolean): void {
    const request = this.request
    if (!request) return
    this.request = null
    this.detachCloseListeners?.()
    this.detachCloseListeners = null
    // Zero side effects either way: the surface owns the request, so closing
    // only reports the outcome (webui-ui: 取消无副作用).
    this.trigger?.focus()
    this.trigger = null
    this.dispatchEvent(
      new CustomEvent<ConfirmOutcomeDetail>(confirmed ? 'ak-confirm' : 'ak-cancel', {
        detail: { request },
        bubbles: true,
        composed: true,
      }),
    )
  }

  private attachCloseListeners(): void {
    const onScroll = () => this.cancel()
    const onResize = () => this.cancel()
    const onPointerDown = (e: PointerEvent) => {
      // Anything outside the layer dismisses it; the composed path bubbles
      // out of this shadow root, so compose the hit-test with the node.
      const overlay = this.overlay
      if (!overlay || !e.composedPath().includes(overlay)) this.cancel()
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      e.preventDefault()
      this.cancel()
    }
    window.addEventListener('scroll', onScroll, true)
    window.addEventListener('resize', onResize)
    document.addEventListener('pointerdown', onPointerDown, true)
    document.addEventListener('keydown', onKeyDown, true)
    this.detachCloseListeners = () => {
      window.removeEventListener('scroll', onScroll, true)
      window.removeEventListener('resize', onResize)
      document.removeEventListener('pointerdown', onPointerDown, true)
      document.removeEventListener('keydown', onKeyDown, true)
    }
  }

  private get overlay(): HTMLElement | null {
    return this.renderRoot.querySelector('.overlay')
  }

  protected updated(changed: Map<string, unknown>): void {
    // Clamp the fixed layer into the viewport once it has real dimensions (a
    // trigger near the right/bottom edge must not overflow).
    if (changed.has('posX') || changed.has('posY') || changed.has('request')) {
      this.clampPosition()
    }
  }

  private clampPosition(): void {
    const overlay = this.overlay
    if (!overlay || !this.request) return
    const rect = overlay.getBoundingClientRect()
    if (rect.width === 0 && rect.height === 0) return
    const margin = 8
    const maxX = Math.max(margin, window.innerWidth - rect.width - margin)
    const maxY = Math.max(margin, window.innerHeight - rect.height - margin)
    const clampedX = Math.min(Math.max(margin, this.posX), maxX)
    const clampedY = Math.min(Math.max(margin, this.posY), maxY)
    if (clampedX !== this.posX || clampedY !== this.posY) {
      this.posX = clampedX
      this.posY = clampedY
    }
  }

  render() {
    const r = this.request
    if (!r) return nothing
    return html`<div
      class="overlay"
      role="alertdialog"
      aria-modal="false"
      aria-label=${r.title}
      style=${`left:${this.posX}px;top:${this.posY}px`}
    >
      <div class="confirm">
        <span class="confirm-text">${r.title}</span>
        ${(r.details ?? []).map((line) => html`<p class="confirm-line">${line}</p>`)}
        <div class="confirm-buttons">
          <button
            class="confirm-action"
            data-tone=${r.tone ?? 'accent'}
            @click=${() => this.confirm()}
          >
            ${r.confirmLabel ?? '确认'}
          </button>
          <button class="confirm-cancel" @click=${() => this.cancel()}>
            ${r.cancelLabel ?? '取消'}
          </button>
        </div>
      </div>
    </div>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-confirm': AkConfirm
  }
}
