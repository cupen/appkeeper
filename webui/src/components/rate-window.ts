/**
 * Log-rate window switch (webui-ui: 单一速率窗口控件 / 资源利用率与日志速率展示).
 *
 * One control per surface, one shared choice: the overview keeps a single
 * page-level switch covering every card, and an app's card head carries its
 * own — both are this element. Changing it saves the preference and
 * broadcasts `ak-rate-window`, so every rate column (and every other switch)
 * follows immediately without the surfaces knowing about each other.
 */

import { LitElement, css, html } from 'lit'
import { customElement, property, state } from 'lit/decorators.js'
import { formatWindow } from '../lib/format.js'
import {
  RATE_WINDOW_CHOICES_S,
  loadRateWindowS,
  saveRateWindowS,
  type RateWindowS,
} from '../lib/prefs.js'
import type { AkSelect, ControlOption } from './controls.js'
import './controls.js'

/** Window choices, in the order the control lists them. */
const RATE_OPTIONS: ControlOption[] = RATE_WINDOW_CHOICES_S.map((s) => ({
  value: String(s),
  label: formatWindow(s),
}))

@customElement('ak-rate-window')
export class AkRateWindow extends LitElement {
  /** Visible caption before the control; the a11y name stays 日志速率窗口. */
  @property() caption = '速率窗口'

  @state() private windowS: RateWindowS = loadRateWindowS()

  static styles = css`
    :host {
      display: inline-flex;
      align-items: center;
      min-width: 0;
    }
  `

  /** Every switch mirrors the one shared choice. */
  private onExternalRate = (e: Event): void => {
    const value = (e as CustomEvent<RateWindowS>).detail
    if (!RATE_WINDOW_CHOICES_S.includes(value)) return
    this.windowS = value
  }

  private onRateChange(e: Event): void {
    const value = Number((e.target as AkSelect).value) as RateWindowS
    if (!RATE_WINDOW_CHOICES_S.includes(value)) return
    this.apply(value)
  }

  private apply(value: RateWindowS): void {
    this.windowS = value
    saveRateWindowS(value)
    window.dispatchEvent(new CustomEvent<RateWindowS>('ak-rate-window', { detail: value }))
  }

  connectedCallback(): void {
    super.connectedCallback()
    window.addEventListener('ak-rate-window', this.onExternalRate)
    this.windowS = loadRateWindowS()
  }

  disconnectedCallback(): void {
    window.removeEventListener('ak-rate-window', this.onExternalRate)
    super.disconnectedCallback()
  }

  render() {
    return html`<ak-select
      class="rate-select"
      caption=${this.caption}
      label="日志速率窗口"
      .options=${RATE_OPTIONS}
      .value=${String(this.windowS)}
      @change=${this.onRateChange}
    ></ak-select>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-rate-window': AkRateWindow
  }
}
