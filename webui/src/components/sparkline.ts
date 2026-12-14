/**
 * Metric sparkline (webui-overview-redesign D8): the trend line of a metrics
 * series, drawn by hand as an inline SVG — no chart library, no new
 * dependency.
 *
 * Three rules come straight from the spec (webui-ui: 资源利用率与日志速率展示):
 * - no history → a placeholder, never a fabricated curve (and never a flat
 *   zero line);
 * - a null point is a *gap*: the program restarted and the resource series
 *   kept its pre-restart points while the log series was cleared, so a
 *   missing sample breaks the line instead of being bridged;
 * - colours come from the theme tokens (accent line + a tinted area), so the
 *   same component reads in both themes.
 *
 * The SVG is decorative (`aria-hidden`); the current value is always rendered
 * as text next to it by the parent (webui-visual-system: 图标体系 — 装饰性图形
 * 不承担语义).
 */

import { LitElement, css, html } from 'lit'
import { customElement, property } from 'lit/decorators.js'

/** Box geometry of one sparkline variant (design D8). */
export interface SparkSize {
  width: number
  height: number
  /** Vertical inset so a flat line never touches the box edge. */
  padding: number
}

/** Table-row variant: the ~96×20px trend next to a value. */
export const SPARK_INLINE: SparkSize = { width: 96, height: 20, padding: 3 }
/** Detail-panel variant: the larger trend under the current value. */
export const SPARK_LARGE: SparkSize = { width: 200, height: 40, padding: 4 }

export interface SparkGeometry {
  /**
   * SVG path data: one `M…L…` sub-path per contiguous run of non-null
   * samples. Empty when nothing is drawable (no history, or every point null).
   */
  d: string
  /** Filled area under each run with at least two points. */
  areas: string[]
  /** Sampled points, nulls included. */
  points: number
  /** Time from the first to the last sample (ms); 0 below two samples. */
  spanMs: number
}

function round(n: number): number {
  return Math.round(n * 100) / 100
}

/**
 * Project a value series into SVG geometry. Pure — the component and its
 * tests share this one implementation.
 *
 * A constant series sits on the vertical centre (a real reading, not a zero
 * baseline); a single point renders as a dot (a zero-length round-cap
 * segment).
 */
export function sparkGeometry(
  values: readonly (number | null | undefined)[],
  ts: readonly number[] = [],
  size: SparkSize = SPARK_INLINE,
): SparkGeometry {
  const { width, height, padding } = size
  const points = values.length
  const spanMs = ts.length > 1 ? Math.max(0, ts[ts.length - 1]! - ts[0]!) : 0
  const nums: number[] = []
  for (const v of values) {
    if (typeof v === 'number' && Number.isFinite(v)) nums.push(v)
  }
  if (nums.length === 0) return { d: '', areas: [], points, spanMs }

  const min = Math.min(...nums)
  const max = Math.max(...nums)
  const inner = Math.max(1, height - padding * 2)
  const xOf = (i: number): number => (points <= 1 ? width / 2 : (i / (points - 1)) * width)
  const yOf = (v: number): number =>
    max - min === 0 ? height / 2 : padding + (1 - (v - min) / (max - min)) * inner

  // Contiguous runs of sampled points: a null is a break, never a bridge.
  const runs: number[][] = []
  let run: number[] = []
  for (let i = 0; i < points; i++) {
    const v = values[i]
    if (typeof v === 'number' && Number.isFinite(v)) {
      run.push(i)
    } else if (run.length > 0) {
      runs.push(run)
      run = []
    }
  }
  if (run.length > 0) runs.push(run)

  const pathOf = (indices: readonly number[]): string => {
    const at = (i: number): string => `${round(xOf(i))} ${round(yOf(values[i]!))}`
    if (indices.length === 1) {
      // A lone sample still has to be visible: round caps turn the zero-length
      // segment into a dot.
      return `M${at(indices[0]!)} l0.01 0`
    }
    return indices.map((i, k) => `${k === 0 ? 'M' : 'L'}${at(i)}`).join(' ')
  }

  const d = runs.map(pathOf).join(' ')
  const areas = runs
    .filter((r) => r.length > 1)
    .map((r) => {
      const first = r[0]!
      const last = r[r.length - 1]!
      return `${pathOf(r)} L${round(xOf(last))} ${height} L${round(xOf(first))} ${height} Z`
    })
  return { d, areas, points, spanMs }
}

@customElement('ak-sparkline')
export class AkSparkline extends LitElement {
  /** Sample values, oldest first; `null` is a gap (render nothing there). */
  @property({ type: Array }) values: (number | null)[] = []
  /** Sample timestamps (epoch ms); only feeds the `data-span-ms` hook. */
  @property({ type: Array }) ts: number[] = []
  /** `inline` = table row / bar, `large` = the detail metrics panel. */
  @property({ reflect: true }) variant: 'inline' | 'large' = 'inline'

  static styles = css`
    :host {
      display: inline-flex;
      align-items: center;
      max-width: 100%;
      vertical-align: middle;
    }
    svg {
      display: block;
      max-width: 100%;
      height: auto;
      /* Line + area both take the accent token, so the trend reads in both
         themes (webui-visual-system: 图标随主题取色). */
      color: var(--ak-accent);
    }
    .area {
      opacity: 0.16;
    }
    /* Placeholder: explanatory text at the minimum type step, never a
       fabricated zero line (webui-ui: 无历史显示占位). */
    .empty {
      font-size: var(--ak-fs-xs);
      color: var(--ak-text-dim);
      white-space: nowrap;
    }
  `

  private get size(): SparkSize {
    return this.variant === 'large' ? SPARK_LARGE : SPARK_INLINE
  }

  private get geometry(): SparkGeometry {
    return sparkGeometry(this.values, this.ts, this.size)
  }

  protected override willUpdate(): void {
    // Stable hooks for the browser pass (cadence + placeholder assertions).
    const g = this.geometry
    this.setAttribute('data-empty', String(g.d === ''))
    this.setAttribute('data-points', String(g.points))
    this.setAttribute('data-span-ms', String(g.spanMs))
  }

  render() {
    const g = this.geometry
    const { width, height } = this.size
    if (g.d === '') {
      return html`<span class="empty" title="暂无历史采样（守护进程刚启动或程序未运行）"
        >无历史</span
      >`
    }
    return html`<svg
      aria-hidden="true"
      width=${width}
      height=${height}
      viewBox="0 0 ${width} ${height}"
      preserveAspectRatio="none"
      fill="none"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      ${g.areas.map(
        (a) => html`<path class="area" d=${a} fill="currentColor" stroke="none"></path>`,
      )}
      <path
        class="line"
        d=${g.d}
        stroke="currentColor"
        stroke-width="1.4"
        vector-effect="non-scaling-stroke"
      ></path>
    </svg>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-sparkline': AkSparkline
  }
}
