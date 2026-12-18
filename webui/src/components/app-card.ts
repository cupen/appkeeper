/**
 * One application card (webui-ui: 全局程序总览 / App 概况 — design D7).
 *
 * The card is chrome only: a head carrying the identity (app name, declared
 * desc, program count and the per-status distribution) plus an optional
 * `tools` slot, and a body slot that the caller fills with one
 * `ak-program-table card`. Both routes render this same element, so the
 * dashboard's cards and an app's overview cannot drift apart, and every card
 * spans the same content column — which is what keeps the shared column grid
 * aligned across cards.
 *
 * Status colour lives on the little distribution dot alone: the card head
 * text stays neutral and the card never takes a status-tinted background
 * (webui-visual-system: 状态的颜色与形状分工).
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { stateLabel } from '../lib/format.js'
import type { ProgramInfo } from '../lib/types.js'

/** One entry of the card-head distribution. */
export interface CardStateCount {
  /** Lifecycle slug as the projection reports it. */
  state: string
  /** Chinese status word (unknown slugs pass through unchanged). */
  label: string
  count: number
}

/**
 * Display order: the states that ask for attention first, the quiet ones
 * last. Unknown slugs follow the same rule after the known ones.
 */
const STATE_ORDER: readonly string[] = [
  'fatal',
  'backoff',
  'stopping',
  'starting',
  'running',
  'exited',
  'stopped',
]

function rankOf(state: string): number {
  const index = STATE_ORDER.indexOf(state)
  return index === -1 ? STATE_ORDER.length : index
}

/** Per-state counts, problem states first, zero-count states omitted. */
export function cardStateCounts(programs: readonly Pick<ProgramInfo, 'state'>[]): CardStateCount[] {
  const counts = new Map<string, number>()
  for (const p of programs) counts.set(p.state, (counts.get(p.state) ?? 0) + 1)
  return [...counts]
    .sort(([a], [b]) => rankOf(a) - rankOf(b) || a.localeCompare(b))
    .map(([state, count]) => ({ state, label: stateLabel(state), count }))
}

@customElement('ak-app-card')
export class AkAppCard extends LitElement {
  /**
   * The card's identity: the app name, or the standalone section's title
   * (`散装程序`) — never a forged app name for a standalone program.
   */
  @property() heading = ''
  /** Owning app id; empty for the standalone card. Exposed as `data-app`. */
  @property() app = ''
  /** Declared app description; empty renders no desc line at all. */
  @property() desc = ''
  /** The card's programs — feeds the count and the status distribution. */
  @property({ type: Array }) programs: ProgramInfo[] = []

  static styles = css`
    :host {
      display: block;
      min-width: 0;
    }
    .card {
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-1);
      overflow: hidden;
      min-width: 0;
    }
    .card-head {
      display: flex;
      align-items: center;
      gap: var(--ak-space-3);
      flex-wrap: wrap;
      padding: var(--ak-space-3) var(--ak-space-4);
      border-bottom: 1px solid var(--ak-border);
    }
    .id {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-1);
      min-width: 0;
      flex: 1 1 auto;
    }
    /* Long names truncate on one line and keep the full text in the title;
       they never grow the head or push the counters out
       (webui-visual-system: 长文本与溢出). */
    .card-title {
      margin: 0;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-size: var(--ak-fs-lg);
      font-weight: 600;
      color: var(--ak-text-bright);
    }
    .card-desc {
      margin: 0;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
    }
    .meta {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-3);
      flex-wrap: wrap;
      margin-left: auto;
    }
    .count {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    /* The distribution is indicator + neutral words + count: colour never
       moves onto the text and the card keeps its own surface
       (webui-visual-system: 卡片头状态分布不染文字). */
    .dist {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-3);
      margin: 0;
      padding: 0;
      list-style: none;
      flex-wrap: wrap;
    }
    .dist-item {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-1);
      white-space: nowrap;
      font-size: var(--ak-fs-sm);
    }
    .dist-item .dot {
      flex: 0 0 auto;
      width: 7px;
      height: 7px;
      border-radius: 50%;
      background: var(--ak-status-dormant);
    }
    .dist-item[data-state='running'] .dot {
      background: var(--ak-status-done);
    }
    .dist-item[data-state='starting'] .dot {
      background: var(--ak-status-starting);
    }
    .dist-item[data-state='stopping'] .dot {
      background: var(--ak-status-queued);
    }
    .dist-item[data-state='backoff'] .dot {
      background: var(--ak-status-working);
    }
    .dist-item[data-state='fatal'] .dot {
      background: var(--ak-status-failed);
    }
    .dist-item .k {
      color: var(--ak-text-dim);
    }
    .dist-item .n {
      color: var(--ak-text);
      font-weight: 600;
      font-variant-numeric: tabular-nums;
    }
    .tools {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      flex-wrap: wrap;
    }
    /* The body is full-bleed: the table's own horizontal padding then equals
       across cards, so the column boundaries line up
       (webui-visual-system: 卡片与内容列对齐). */
    .card-body {
      min-width: 0;
    }
  `

  render() {
    const counts = cardStateCounts(this.programs)
    const title = this.heading || '散装程序'
    const label = this.programs.length > 0 ? `${title}，${this.programs.length} 个程序` : title
    return html`<section class="card" data-app=${this.app || 'standalone'} aria-label=${label}>
      <header class="card-head">
        <div class="id">
          <h2 class="card-title" title=${this.desc ? `${title} — ${this.desc}` : title}>
            ${title}
          </h2>
          ${this.desc
            ? html`<p class="card-desc" title=${this.desc}>${this.desc}</p>`
            : nothing}
        </div>
        <div class="meta">
          <span class="count">${this.programs.length} 个程序</span>
          ${counts.length > 0
            ? html`<ul class="dist" aria-label="状态分布">
                ${counts.map(
                  (c) => html`<li
                    class="dist-item"
                    data-state=${c.state}
                    title=${`${c.label} ${c.count} 个程序`}
                    aria-label=${`${c.label} ${c.count} 个程序`}
                  >
                    <span class="dot" aria-hidden="true"></span>
                    <span class="k">${c.label}</span>
                    <span class="n">${c.count}</span>
                  </li>`,
                )}
              </ul>`
            : nothing}
        </div>
        <div class="tools"><slot name="tools"></slot></div>
      </header>
      <div class="card-body"><slot></slot></div>
    </section>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-app-card': AkAppCard
  }
}
