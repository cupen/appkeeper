/**
 * Daemon overview bar (webui-ui: 守护进程概况): config source, monitor
 * interval, uptime, system CPU/memory — the page-level strip that covers
 * every app — plus the refresh-frequency selector (1/3/5/10s, default 3s,
 * persisted). The selector throttles LIST/METRIC display updates only; log
 * following is realtime regardless (webui-ui: 刷新频率控制). The daemon
 * version lives only in the sidebar brand slot (webui-ui: 品牌位版本号) —
 * this bar deliberately does not repeat it.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, query, state } from 'lit/decorators.js'
import { ConsoleController, consoleStore, type ConsoleStore } from '../lib/store.js'
import type { PendingDoc } from '../lib/types.js'
import { formatBytes, formatPercent, formatUptime } from '../lib/format.js'
import { REFRESH_CHOICES_MS, loadRefreshMs, saveRefreshMs, type RefreshMs } from '../lib/prefs.js'
import { scrollbarStyles } from '../styles/shared.js'
import './confirm.js'
import type { AkConfirm, ConfirmOutcomeDetail } from './confirm.js'

@customElement('ak-overview-bar')
export class AkOverviewBar extends LitElement {
  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  /** The shared confirmation layer (design D5 — no browser dialogs). */
  @query('ak-confirm') private confirm!: AkConfirm

  private console: ConsoleController | null = null

  private get consoleState() {
    return (
      this.console?.snapshot ?? {
        doc: null,
        transport: 'connecting' as const,
        mode: 'daemon' as const,
      }
    )
  }

  /** `ak dev` host: no pending projection and no apply entry (7.2). */
  private get devMode(): boolean {
    return this.consoleState.mode === 'dev'
  }

  @state() private refreshMs: RefreshMs = loadRefreshMs()
  @state() private applying = false
  @state() private applyResult: string | null = null
  @state() private applyError: string | null = null

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-2);
      /* No horizontal padding: ak-app main owns the single page gutter so
         this bar's left/right edges match every routed view. */
    }
    .pending {
      display: flex;
      align-items: center;
      flex-wrap: wrap;
      gap: var(--ak-space-2) var(--ak-space-3);
      padding: var(--ak-space-2) var(--ak-space-3);
      /* Low-saturation strip: tone lives in the border, the text stays on the
         regular text token so the contrast holds in both themes
         (webui-visual-system: App 概况汇总提示条降噪). */
      background: var(--ak-surface);
      border: 1px solid color-mix(in srgb, var(--ak-accent-strong, #6366f1) 45%, var(--ak-border));
      border-radius: var(--ak-radius-lg, 10px);
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text);
    }
    .pending .badge {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      font-weight: 600;
      color: var(--ak-text-bright);
    }
    .pending .count {
      display: inline-grid;
      place-items: center;
      min-width: 18px;
      height: 18px;
      padding: 0 var(--ak-space-1);
      border-radius: var(--ak-radius-full);
      background: var(--ak-accent-strong, #6366f1);
      color: var(--ak-accent-ink, #fff);
      font-size: var(--ak-fs-xs, 12px);
      font-weight: 700;
    }
    .pending .detail {
      color: var(--ak-text-dim);
      max-width: 46ch;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .pending .actions {
      margin-left: auto;
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
    }
    .pending .restart-opt {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-1);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-xs, 12px);
      cursor: pointer;
    }
    .pending button {
      height: var(--ak-control-h, 32px);
      padding: 0 var(--ak-space-3);
      border: 1px solid var(--ak-border);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      font: inherit;
      font-size: var(--ak-fs-sm, 13px);
      border-radius: var(--ak-radius-sm, 6px);
      cursor: pointer;
      box-sizing: border-box;
    }
    .pending button[data-primary='true'] {
      background: var(--ak-accent-strong, #6366f1);
      border-color: transparent;
      color: var(--ak-accent-ink, #fff);
      font-weight: 600;
    }
    .pending button:disabled {
      opacity: 0.55;
      cursor: default;
    }
    .apply-result {
      padding: var(--ak-space-2) var(--ak-space-3);
      font-size: var(--ak-fs-sm, 13px);
      white-space: pre-wrap;
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg, 10px);
      color: var(--ak-text-dim);
      max-height: 12em;
      overflow-y: auto;
    }
    .apply-result[data-error='true'] {
      border-color: var(--ak-status-failed, #ef4444);
      color: var(--ak-text);
    }

    /* Daemon overview: an explicit grid, never flex-wrap. Fixed breakpoints
     *   ≥1120px — one row of six columns;
     *   720–1119px — two rows (config/uptime/monitor, then CPU/mem/refresh);
     *   ≤720px — two columns so nothing is pushed off-screen.
     * Metric values never truncate: at a narrow width the bar folds into the
     * next row instead of ellipsising a number
     * (webui-visual-system: 顶栏指标完整显示). Only the config path is allowed
     * to truncate — a path is not a metric. No version cell: the daemon
     * version lives only in the sidebar brand slot (webui-ui: 品牌位版本号与
     * 关于对话框). No margin-left:auto anywhere: a lone control cannot jump to
     * a row's right edge (webui-visual-system: 断点行为). */
    .bar {
      display: grid;
      grid-template-areas: 'config uptime monitor cpu mem refresh';
      /* The CPU/memory tracks are floors big enough for label + value + a
         decorative meter, so no value is squeezed below its content width. */
      grid-template-columns:
        minmax(0, 1fr) max-content max-content
        minmax(150px, 0.85fr) minmax(210px, 1fr) max-content;
      align-items: center;
      gap: var(--ak-space-2);
      padding: var(--ak-space-2) var(--ak-space-3);
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg, 10px);
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text-dim);
    }
    @media (max-width: 1119.98px) {
      .bar {
        grid-template-areas:
          'config uptime monitor'
          'cpu mem refresh';
        /* Row 1 keeps the config path as the only flexible track (a path may
           ellipsise). Row 2 gives CPU the stretchy track — its meter absorbs
           the slack — while memory and the refresh control size to content,
           so neither a value nor the refresh selector is ever squeezed out. */
        grid-template-columns: minmax(0, 1fr) max-content max-content;
      }
    }
    /* Below 900px the two meter bars give way to their numbers: they are
       decoration (role=presentation), and dropping them is what keeps every
       metric value and the refresh control inside the row at 820px without
       an ellipsis. The values themselves never shrink. */
    @media (max-width: 899.98px) {
      .bar .meter {
        display: none;
      }
    }
    /* Two columns, five rows. Every row must declare exactly as many cells as
       there are tracks: a ragged row (the old one-cell 'config' first row)
       makes the browser drop the whole grid-template-areas declaration,
       silently falling back to the wide three-column layout (design D2). */
    @media (max-width: 719.98px) {
      .bar {
        grid-template-areas:
          'config config'
          'uptime monitor'
          'cpu cpu'
          'mem mem'
          'refresh refresh';
        grid-template-columns: minmax(0, 1fr) max-content;
      }
    }
    .item {
      display: flex;
      align-items: baseline;
      gap: var(--ak-space-1);
      min-width: 0;
      white-space: nowrap;
    }
    .config {
      grid-area: config;
    }
    .uptime {
      grid-area: uptime;
    }
    .monitor {
      grid-area: monitor;
    }
    .cpu {
      grid-area: cpu;
    }
    .mem {
      grid-area: mem;
    }
    .item .k {
      /* Metric labels are explanatory text: sm step, secondary colour, no
         upper-casing (webui-visual-system: 文字对比度与标签语言). */
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text-dim);
      flex: 0 0 auto;
    }
    /* A metric value never shrinks: if the track is too tight the label or
       the decorative meter gives way, not the number
       (webui-visual-system: 顶栏指标完整显示). */
    .item .v {
      flex: 0 0 auto;
      color: var(--ak-text);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    /* A long config path truncates instead of widening the row; the title
       attribute on the item keeps the full path reachable. A path is a
       location, not a metric — it is the only value allowed to ellipsise. */
    .config .v {
      flex: 0 1 auto;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .meter {
      position: relative;
      flex: 1 1 48px;
      height: 4px;
      min-width: 0;
      align-self: center;
      border-radius: var(--ak-radius-full);
      background: var(--ak-surface-3);
      overflow: hidden;
    }
    .meter > span {
      position: absolute;
      inset: 0 auto 0 0;
      border-radius: var(--ak-radius-full);
      background: var(--ak-accent-strong);
      transition: width 0.4s var(--ak-ease, ease);
    }
    .meter > span[data-hot='true'] {
      background: var(--ak-signal);
    }
    .refresh {
      grid-area: refresh;
      justify-self: end;
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
    }
    .refresh select {
      height: var(--ak-control-h, 32px);
      padding: 0 var(--ak-space-2);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-size: var(--ak-fs-sm, 13px);
      box-sizing: border-box;
    }
    .refresh label {
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text-dim);
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.console = new ConsoleController(this, this.store)
  }

  private pendingCount(): number {
    const pending = this.consoleState.doc?.pending
    return (
      (pending?.programs.length ?? 0) +
      (pending?.apps_added.length ?? 0) +
      (pending?.apps_removed.length ?? 0) +
      (pending?.daemon_hints.length ?? 0)
    )
  }

  /**
   * Open the console's own confirmation layer (design D5). The request names
   * the scope (everything) and the `--restart` state, and nothing is sent
   * before the confirm button.
   */
  private onApply(trigger: HTMLElement): void {
    if (this.applying) return
    const rect = trigger.getBoundingClientRect()
    this.confirm.open({
      kind: 'apply',
      title: '应用全部待应用变更？',
      details: [
        `范围：全部应用（${this.pendingCount()} 项待应用）`,
        '--restart 状态：关（变更的程序停止后以新定义重建；手动停止的保持停止）',
      ],
      confirmLabel: '应用全部',
      tone: 'accent',
      x: rect.left,
      y: rect.bottom + 4,
      trigger,
    })
  }

  private onConfirm = (e: Event): void => {
    const { request } = (e as CustomEvent<ConfirmOutcomeDetail>).detail
    if (request.kind !== 'apply') return
    void this.runApply()
  }

  private async runApply(): Promise<void> {
    if (this.applying) return
    this.applying = true
    this.applyError = null
    this.applyResult = null
    try {
      this.applyResult = await this.store.apply({})
    } catch (e) {
      this.applyError = String(e instanceof Error ? e.message : e)
    } finally {
      this.applying = false
    }
  }

  private pendingOneLiner(p: PendingDoc | undefined): string {
    if (!p) return ''
    const parts: string[] = []
    if (p.programs.length) parts.push(`${p.programs.length} 个程序配置有变化`)
    if (p.apps_added.length) parts.push(`新增 app: ${p.apps_added.join(', ')}`)
    if (p.apps_removed.length) parts.push(`注销 app: ${p.apps_removed.join(', ')}`)
    if (p.daemon_hints.length) parts.push(p.daemon_hints[0]!)
    if (p.errors.length) parts.push(`${p.errors.length} 个应用检出失败`)
    return parts.join(' · ')
  }

  private onRefreshChange(e: Event): void {
    const value = Number((e.target as HTMLSelectElement).value) as RefreshMs
    this.refreshMs = value
    saveRefreshMs(value)
    this.store.setRefreshInterval(value)
  }

  render() {
    const { doc } = this.consoleState
    const daemon = doc?.daemon
    const sys = daemon?.system
    const memPct =
      sys && sys.mem_total_bytes > 0
        ? Math.min(100, (sys.mem_used_bytes / sys.mem_total_bytes) * 100)
        : null
    const pending = this.consoleState.doc?.pending
    const pendingCount = this.devMode ? 0 : this.pendingCount()
    const flash = this.store.flash
    return html`
      ${flash
        ? html`<div
            class="pending"
            role=${flash.ok ? 'status' : 'alert'}
            aria-label="操作结果"
          >
            <span class="detail">${flash.text}</span>
            <span class="actions">
              <button @click=${() => this.store.clearFlash()} title="关闭提示">关闭</button>
            </span>
          </div>`
        : nothing}
      ${pendingCount > 0
        ? html`<div class="pending" role="alert" aria-label="待应用变更">
            <span class="badge">待应用变更 <span class="count">${pendingCount}</span></span>
            <span class="detail">${this.pendingOneLiner(pending)}</span>
            <span class="actions">
              <button
                data-primary="true"
                ?disabled=${this.applying}
                @click=${(e: Event) => this.onApply(e.currentTarget as HTMLElement)}
                title="应用全部待应用变更（变更程序停止后重建重启，手动停止的保持停止）"
              >
                ${this.applying ? '应用中…' : 'Apply 全部'}
              </button>
            </span>
          </div>`
        : nothing}
      ${this.applyResult || this.applyError
        ? html`<div
            class="pending"
            role=${this.applyError ? 'alert' : 'status'}
            aria-label="apply 结果"
          >
            ${this.applyResult
              ? html`<span class="detail">${this.applyResult}</span>`
              : nothing}
            ${this.applyError
              ? html`<span class="detail" data-error="true">${this.applyError}</span>`
              : nothing}
          </div>`
        : nothing}
      <div class="bar" role="status" aria-label="守护进程概况">
        <span class="item config" title=${daemon?.config_source ?? ''}>
          <span class="k">配置</span>
          <span class="v">${daemon?.config_source ?? '—'}</span>
        </span>
        <span class="item uptime"
          ><span class="k">运行时长</span
          ><span class="v">${formatUptime(daemon?.uptime_secs)}</span></span
        >
        <span class="item monitor"
          ><span class="k">巡检</span
          ><span class="v">${daemon ? `${daemon.monitor_interval}s` : '—'}</span></span
        >
        <span class="item cpu">
          <span class="k">系统 CPU</span>
          <span class="v">${formatPercent(sys?.cpu_percent ?? null)}</span>
          <span class="meter" role="presentation"
            ><span data-hot=${(sys?.cpu_percent ?? 0) > 75} style=${`width:${sys?.cpu_percent ?? 0}%`}></span
          ></span>
        </span>
        <span class="item mem">
          <span class="k">系统内存</span>
          <span class="v">
            ${sys ? `${formatBytes(sys.mem_used_bytes)} / ${formatBytes(sys.mem_total_bytes)}` : '—'}
          </span>
          <span class="meter" role="presentation"
            ><span data-hot=${(memPct ?? 0) > 90} style=${`width:${memPct ?? 0}%`}></span
          ></span>
        </span>
        <span class="refresh">
          <label for="refresh-select">刷新</label>
          <select id="refresh-select" .value=${String(this.refreshMs)} @change=${this.onRefreshChange}>
            ${REFRESH_CHOICES_MS.map(
              (ms) => html`<option value=${ms} ?selected=${ms === this.refreshMs}>${ms / 1000}s</option>`,
            )}
          </select>
        </span>
      </div>
      <ak-confirm @ak-confirm=${this.onConfirm}></ak-confirm>
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-overview-bar': AkOverviewBar
  }
}
