/**
 * Health summary bar (webui-ui: 健康摘要条 — ADDED by
 * webui-overview-redesign). One strip at the top of the overview that answers
 * "is anything wrong?" without drilling into any app:
 *
 * - program counts per status (运行中 / 退避中 / 已退出 / 故障) over the WHOLE
 *   projection, standalone programs included — the four counts always sum to
 *   the total program count;
 * - the number of pending config changes;
 * - system CPU and memory, each with its current value and the last 5
 *   minutes' trend from the daemon's retained history.
 *
 * The component is presentation-only (the page passes the projection + the
 * system series), and a missing history renders a placeholder — never a flat
 * zero line (webui-ui: 无历史时不伪造).
 */

import { LitElement, css, html } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { formatBytes, formatPercent } from '../lib/format.js'
import type { PendingDoc, StatusDoc, SystemSeries } from '../lib/types.js'
import './sparkline.js'

/** The four status buckets the summary reports (webui-ui: 健康摘要条). */
export type StateBucket = 'running' | 'backoff' | 'exited' | 'fatal'

export interface StateBucketInfo {
  bucket: StateBucket
  label: string
}

/** Display order: the two "your move" buckets first, then quiet states. */
export const STATE_BUCKETS: readonly StateBucketInfo[] = [
  { bucket: 'running', label: '运行中' },
  { bucket: 'backoff', label: '退避中' },
  { bucket: 'exited', label: '已退出' },
  { bucket: 'fatal', label: '故障' },
]

export type StateCounts = Record<StateBucket, number>

/**
 * Bucket every projected program by lifecycle state. Transitional states fold
 * into the state they are heading for (starting / stopping are still "up" for
 * supervision purposes), and any unknown slug lands in 已退出 so the counts
 * always add up to the program total (webui-ui: 计数覆盖散装程序 — 各状态计数
 * 之和等于全部程序数).
 */
export function summarizeStates(programs: readonly { state: string }[]): StateCounts {
  const counts: StateCounts = { running: 0, backoff: 0, exited: 0, fatal: 0 }
  for (const p of programs) {
    switch (p.state) {
      case 'running':
      case 'starting':
      case 'stopping':
        counts.running++
        break
      case 'backoff':
        counts.backoff++
        break
      case 'fatal':
        counts.fatal++
        break
      default:
        counts.exited++
        break
    }
  }
  return counts
}

/** Number of pending config changes (every kind the apply step consumes). */
export function pendingChangeCount(pending: PendingDoc | null | undefined): number {
  if (!pending) return 0
  return (
    pending.programs.length +
    pending.apps_added.length +
    pending.apps_removed.length +
    pending.daemon_hints.length
  )
}

@customElement('ak-health-summary')
export class AkHealthSummary extends LitElement {
  /** The status projection; `null` before the first snapshot. */
  @property({ attribute: false }) doc: StatusDoc | null = null
  /** The retained system metrics window (`store.metrics.system`). */
  @property({ attribute: false }) system: SystemSeries | null = null

  static styles = css`
    :host {
      display: block;
    }
    /* Wraps by a fixed rule: each group keeps its content width and moves to
       the next row instead of squeezing a number
       (webui-visual-system: 摘要条不截断). */
    .summary {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: var(--ak-space-2) var(--ak-space-4);
      padding: var(--ak-space-2) var(--ak-space-3);
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-1);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
    }
    .counts {
      display: inline-flex;
      flex-wrap: wrap;
      align-items: center;
      gap: var(--ak-space-2) var(--ak-space-3);
      margin: 0;
      padding: 0;
      list-style: none;
    }
    /* Counts: the summary bar's big numbers (--ak-fs-xl, tokens.css). The
       status colour lives only on the indicator dot — the words stay neutral
       (webui-visual-system: 状态的颜色与形状分工). */
    .count {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      white-space: nowrap;
    }
    .count .dot {
      flex: 0 0 auto;
      width: 7px;
      height: 7px;
      border-radius: 50%;
      background: var(--ak-status-dormant);
    }
    .count[data-bucket='running'] .dot {
      background: var(--ak-status-done);
    }
    .count[data-bucket='backoff'] .dot {
      background: var(--ak-status-working);
    }
    .count[data-bucket='fatal'] .dot {
      background: var(--ak-status-failed);
    }
    .count .n {
      font-size: var(--ak-fs-xl);
      line-height: 1;
      font-weight: 650;
      color: var(--ak-text-bright);
      font-variant-numeric: tabular-nums;
      min-width: 1ch;
    }
    .count .k {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
    }
    .pending {
      display: inline-flex;
      align-items: baseline;
      gap: var(--ak-space-1);
      white-space: nowrap;
    }
    .pending .n {
      font-size: var(--ak-fs-xl);
      line-height: 1;
      font-weight: 650;
      color: var(--ak-text-bright);
      font-variant-numeric: tabular-nums;
    }
    .item {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      white-space: nowrap;
    }
    .item .k {
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
    }
    .item .v {
      font-size: var(--ak-fs-md);
      color: var(--ak-text);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    .item .unit {
      font-size: var(--ak-fs-xs);
      color: var(--ak-text-dim);
    }
  `

  private get counts(): StateCounts {
    return summarizeStates(this.doc?.programs ?? [])
  }

  private get pendingCount(): number {
    return pendingChangeCount(this.doc?.pending)
  }

  render() {
    const counts = this.counts
    const total = this.doc?.programs.length ?? 0
    const sys = this.doc?.daemon.system
    const series = this.system
    return html`<section
      class="summary"
      role="group"
      aria-label=${total > 0 ? `健康摘要：共 ${total} 个程序` : '健康摘要'}
    >
      <ul class="counts" aria-label="程序状态计数">
        ${STATE_BUCKETS.map(
          (b) => html`<li
            class="count"
            data-bucket=${b.bucket}
            aria-label=${`${b.label} ${counts[b.bucket]} 个程序`}
          >
            <span class="dot" aria-hidden="true"></span>
            <span class="n" data-count=${b.bucket}>${counts[b.bucket]}</span>
            <span class="k">${b.label}</span>
          </li>`,
        )}
      </ul>
      <span class="pending" aria-label="待应用变更数">
        <span class="n" data-count="pending">${this.pendingCount}</span>
        <span class="k">待应用</span>
      </span>
      <span class="item">
        <span class="k">系统 CPU</span>
        <span class="v">${formatPercent(sys?.cpu_percent ?? null)}</span>
        <ak-sparkline .values=${series?.cpu ?? []} .ts=${series?.ts ?? []}></ak-sparkline>
      </span>
      <span class="item">
        <span class="k">系统内存</span>
        <span class="v"
          >${sys
            ? `${formatBytes(sys.mem_used_bytes)} / ${formatBytes(sys.mem_total_bytes)}`
            : '—'}</span
        >
        <ak-sparkline
          .values=${series?.mem_used ?? []}
          .ts=${series?.ts ?? []}
        ></ak-sparkline>
      </span>
    </section>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-health-summary': AkHealthSummary
  }
}
