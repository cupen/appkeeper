/**
 * Global custom-action result panel (webui-ui: 自定义动作入口与结果反馈;
 * design D4).
 *
 * Mounted once at the app-shell layer, so results survive route changes
 * until the user closes them. Each card names `程序.动作`, the exit result
 * (成功 / 失败 / 超时), the elapsed time and the output tail in a mono block
 * the user can select and copy. A rejected duplicate (409, "already
 * running") is a one-line hint, never a card.
 *
 * The store owns the data: this component is a pure renderer over
 * `actionOutcomes` / `actionHint`.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, state } from 'lit/decorators.js'
import { formatDurationMs } from '../lib/format.js'
import {
  ConsoleController,
  consoleStore,
  type ActionOutcome,
  type ConsoleStore,
} from '../lib/store.js'
import { scrollbarStyles } from '../styles/shared.js'

/** Short exit-result word for one outcome (never empty). */
export function outcomeLabel(o: ActionOutcome): string {
  switch (o.status) {
    case 'ok':
      return '成功'
    case 'timeout':
      return '超时'
    case 'failed':
      return o.exitCode === null ? '失败（未正常退出）' : `失败（退出码 ${o.exitCode}）`
    case 'error':
      return `失败：${o.error ?? '未知错误'}`
  }
}

@customElement('ak-action-results')
export class AkActionResults extends LitElement {
  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  private console: ConsoleController | null = null

  /** Id of the card whose output was just copied (button feedback). */
  @state() private copiedId: number | null = null

  private get outcomes(): readonly ActionOutcome[] {
    return this.store.actionOutcomes
  }

  private get hint(): string | null {
    return this.store.actionHint
  }

  /** Actions still running: shown as one line each (design D4). */
  private get running(): readonly { program: string; action: string }[] {
    return this.store.runningActionList
  }

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      position: fixed;
      right: var(--ak-space-5);
      bottom: var(--ak-space-5);
      z-index: 900;
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-2);
      width: min(460px, calc(100vw - var(--ak-space-8)));
      max-height: 70vh;
      overflow-y: auto;
      pointer-events: none;
    }
    .hint,
    .card {
      pointer-events: auto;
      box-sizing: border-box;
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-2);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text);
    }
    /* 409: one line, dismissible, never a result card (design D4). The tone
       rides the border; the text keeps the regular token so it clears 4.5:1
       (webui-visual-system: 文字对比度). */
    .hint {
      display: flex;
      align-items: center;
      gap: var(--ak-space-2);
      padding: var(--ak-space-2) var(--ak-space-3);
      color: var(--ak-text);
      border-color: var(--ak-status-working-border);
      background: var(--ak-surface);
    }
    .hint .text {
      flex: 1;
      min-width: 0;
    }
    /* One line per action still running, after the trigger overlay closed. */
    .running {
      pointer-events: auto;
      box-sizing: border-box;
      padding: var(--ak-space-2) var(--ak-space-3);
      background: var(--ak-surface);
      border: 1px solid var(--ak-status-working-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-2);
      color: var(--ak-status-working);
      font-size: var(--ak-fs-sm);
    }
    .card {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-1);
      padding: var(--ak-space-2) var(--ak-space-3) var(--ak-space-3);
      border-left: 3px solid var(--ak-status-dormant);
    }
    .card[data-status='ok'] {
      border-left-color: var(--ak-status-done);
    }
    .card[data-status='failed'],
    .card[data-status='error'] {
      border-left-color: var(--ak-status-failed);
    }
    .card[data-status='timeout'] {
      border-left-color: var(--ak-status-working);
    }
    .card-head {
      display: flex;
      align-items: center;
      gap: var(--ak-space-2);
      min-width: 0;
    }
    .name {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-sm);
      font-weight: 600;
      color: var(--ak-text-bright);
    }
    .status {
      flex: 0 0 auto;
      font-weight: 600;
    }
    .card[data-status='ok'] .status {
      color: var(--ak-status-done);
    }
    .card[data-status='failed'] .status,
    .card[data-status='error'] .status {
      color: var(--ak-status-failed);
    }
    .card[data-status='timeout'] .status {
      color: var(--ak-status-working);
    }
    .meta {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      font-variant-numeric: tabular-nums;
    }
    /* Output tail: mono, selectable, its own scroll (no page growth). */
    .output {
      margin: var(--ak-space-1) 0 0;
      padding: var(--ak-space-2);
      max-height: 14em;
      overflow: auto;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      background: var(--ak-well);
      color: var(--ak-text);
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-xs);
      white-space: pre-wrap;
      word-break: break-all;
      user-select: text;
    }
    .card-actions {
      display: flex;
      justify-content: flex-end;
      gap: var(--ak-space-2);
      margin-top: var(--ak-space-1);
    }
    .btn {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-3);
      box-sizing: border-box;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      font: inherit;
      font-size: var(--ak-fs-xs);
      cursor: pointer;
    }
    .btn:hover {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .btn:focus-visible {
      outline: var(--ak-focus-ring, 1px solid var(--ak-accent-strong));
      outline-offset: 1px;
    }
    .btn[data-copied='true'] {
      color: var(--ak-status-done);
      border-color: var(--ak-status-done-border);
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.console = new ConsoleController(this, this.store)
  }

  private async copy(o: ActionOutcome): Promise<void> {
    try {
      await navigator.clipboard?.writeText(o.output)
      this.copiedId = o.id
    } catch {
      /* clipboard unavailable (insecure context): the text stays selectable */
    }
  }

  private renderCard(o: ActionOutcome) {
    // A failed request (404, network error) produced no run: the card names
    // only the reason, with no elapsed time, output block or copy button.
    const isError = o.status === 'error'
    return html`<section class="card" data-status=${o.status} data-action-id=${o.id} role="status">
      <div class="card-head">
        <span class="name" title=${`${o.program}.${o.action}`}>${o.program}.${o.action}</span>
        <span class="status">${outcomeLabel(o)}</span>
      </div>
      ${isError
        ? nothing
        : html`<div class="meta">耗时 ${formatDurationMs(o.durationMs)}</div>
            <pre class="output" aria-label=${`${o.program}.${o.action} 输出尾部`}>${
              o.output || '（无输出）'
            }</pre>`}
      <div class="card-actions">
        ${isError
          ? nothing
          : html`<button
              class="btn copy"
              data-copied=${this.copiedId === o.id}
              @click=${() => void this.copy(o)}
            >
              ${this.copiedId === o.id ? '已复制' : '复制输出'}
            </button>`}
        <button
          class="btn close"
          aria-label=${`关闭 ${o.program}.${o.action} 结果`}
          @click=${() => this.store.dismissActionOutcome(o.id)}
        >
          关闭
        </button>
      </div>
    </section>`
  }

  render() {
    if (!this.console) return nothing
    const outcomes = this.outcomes
    const hint = this.hint
    const running = this.running
    if (outcomes.length === 0 && !hint && running.length === 0) return nothing
    return html`
      ${hint
        ? html`<div class="hint" role="status" aria-label="动作提示">
            <span class="text">${hint}</span>
            <button class="btn" @click=${() => this.store.dismissActionHint()}>关闭</button>
          </div>`
        : nothing}
      ${running.map(
        (r) => html`<div class="running" role="status">
          正在执行 ${r.program}.${r.action}…
        </div>`,
      )}
      ${outcomes.map((o) => this.renderCard(o))}
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-action-results': AkActionResults
  }
}
