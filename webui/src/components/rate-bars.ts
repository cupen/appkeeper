/**
 * Four-window log-rate comparison (webui-ui: 资源利用率与日志速率展示 —
 * 「进程详情另 SHALL 以四窗口小柱呈现 1s / 10s / 1min / 5min 四个窗口的速率对比」).
 *
 * Four columns, one per rate window, each with an output bar (accent) and an
 * error bar (failed hue) plus its readable value. Heights are normalised
 * against the largest rate in the set, so the *shape* of the comparison is
 * visible without a chart library; a zero rate keeps a 1px baseline tick
 * instead of collapsing the column. The bars are decorative (`aria-hidden`);
 * every window's number is rendered as text.
 */

import { LitElement, css, html } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { formatRate } from '../lib/format.js'
import type { LogRates, StreamRate } from '../lib/types.js'

/** Tallest bar in the mini-chart (px). */
const BAR_MAX = 20
/** A zero rate still draws a hairline so the column never looks empty. */
const BAR_MIN = 1

/** The four windows, in ascending order (the spec's 1s / 10s / 1min / 5min). */
export const RATE_WINDOWS = [
  { key: 'w1', label: '1s' },
  { key: 'w10', label: '10s' },
  { key: 'w60', label: '1m' },
  { key: 'w300', label: '5m' },
] as const

export type RateWindowKey = (typeof RATE_WINDOWS)[number]['key']

export interface RateBarColumn {
  key: RateWindowKey
  label: string
  /** Output rate (lines/s) for this window. */
  out: number
  /** Error rate (lines/s) for this window. */
  err: number
  /** Output bar height in px. */
  outHeight: number
  /** Error bar height in px. */
  errHeight: number
}

const ZERO: StreamRate = { w1: 0, w10: 0, w60: 0, w300: 0 }

function heightOf(value: number, peak: number): number {
  if (!Number.isFinite(value) || value <= 0 || peak <= 0) return BAR_MIN
  return Math.max(BAR_MIN, Math.round((value / peak) * BAR_MAX))
}

/**
 * Normalise both streams across all four windows. Pure — the component and
 * its tests share the scaling rule.
 */
export function rateBarColumns(rates: LogRates | null | undefined): RateBarColumn[] {
  const out = rates?.out ?? ZERO
  const err = rates?.err ?? ZERO
  const peak = Math.max(
    0,
    ...RATE_WINDOWS.flatMap((w) => [out[w.key] ?? 0, err[w.key] ?? 0]),
  )
  return RATE_WINDOWS.map((w) => ({
    key: w.key,
    label: w.label,
    out: out[w.key] ?? 0,
    err: err[w.key] ?? 0,
    outHeight: heightOf(out[w.key] ?? 0, peak),
    errHeight: heightOf(err[w.key] ?? 0, peak),
  }))
}

@customElement('ak-rate-bars')
export class AkRateBars extends LitElement {
  /** Per-window rates from the status projection (`program.log_rate`). */
  @property({ attribute: false }) rates: LogRates | null = null
  /** Accessible name of the group. */
  @property() label = '日志速率四窗口对比'

  static styles = css`
    :host {
      display: inline-flex;
      min-width: 0;
    }
    .windows {
      display: inline-flex;
      align-items: flex-end;
      gap: var(--ak-space-3);
    }
    .window {
      display: inline-flex;
      flex-direction: column;
      align-items: center;
      gap: 2px;
      min-width: 0;
    }
    /* Two bars per window: output (accent) and error (failed hue). */
    .bars {
      display: inline-flex;
      align-items: flex-end;
      gap: 2px;
      height: ${BAR_MAX + 2}px;
    }
    .bar {
      display: block;
      width: 5px;
      border-radius: 1px 1px 0 0;
      background: var(--ak-accent);
    }
    .bar.err {
      background: var(--ak-status-failed);
    }
    .label {
      font-size: var(--ak-fs-xs);
      color: var(--ak-text-dim);
      font-variant-numeric: tabular-nums;
    }
    .value {
      font-size: var(--ak-fs-xs);
      color: var(--ak-text);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
  `

  render() {
    const columns = rateBarColumns(this.rates)
    return html`<span class="windows" role="group" aria-label=${this.label}>
      ${columns.map(
        (c) => html`<span
          class="window"
          data-window=${c.label}
          title=${`${c.label} 窗口：输出 ${formatRate(c.out)} · 错误 ${formatRate(c.err)}`}
        >
          <span class="bars" aria-hidden="true">
            <i class="bar out" style=${`height:${c.outHeight}px`}></i>
            <i class="bar err" style=${`height:${c.errHeight}px`}></i>
          </span>
          <span class="label">${c.label}</span>
          <span class="value">${formatRate(c.out)}</span>
        </span>`,
      )}
    </span>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-rate-bars': AkRateBars
  }
}
