/**
 * Program detail (webui-ui: 进程详情 + 单程序控制): one single-column
 * information flow — title row (breadcrumb / name / badge / actions) →
 * compact metric strip (PID, uptime, exits, CPU, memory, health) → mono
 * command block (command + working directory) → fatal / last-exit notices →
 * the log viewer, which takes the remaining height (design D8).
 *
 * Status shape is owned by `ak-status-badge`; the title carries no duplicate
 * glyph. Program control is one row-tail trigger that opens the shared
 * `ak-action-menu` (right-click anywhere on the page opens the same menu —
 * webui-ui: 单程序控制); there is no resident start/stop/restart button group
 * and no browser dialog. Action feedback rides the page's notice strip via
 * the menu's `program-action-result` event.
 *
 * A standalone record (`ak run` product, `app === ''`) shows 「散装程序」 in
 * place of the app breadcrumb and gains the removal entry for its `adhoc/`
 * record (add-standalone-programs D6/D7); app-internal programs keep the
 * plain breadcrumb and have no per-program removal (their boundary is the
 * app).
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, query, state } from 'lit/decorators.js'
import { ConsoleController, consoleStore, type ConsoleStore } from '../lib/store.js'
import {
  formatBytes,
  formatLastExit,
  formatPercent,
  formatRate,
  formatUptime,
  stateLabel,
} from '../lib/format.js'
import { loadRateWindowS, type RateWindowS } from '../lib/prefs.js'
import type { ProgramActionInfo, ProgramInfo } from '../lib/types.js'
import { navigate } from '../router.js'
import {
  AkActionMenu,
  hasMenuActions,
  type ProgramActionResultDetail,
} from '../components/action-menu.js'
import '../components/action-menu.js'
import '../components/confirm.js'
import '../components/status-badge.js'
import '../components/log-viewer.js'
import '../components/rate-bars.js'
import '../components/sparkline.js'
import type { AkConfirm, ConfirmOutcomeDetail } from '../components/confirm.js'
import { scrollbarStyles } from '../styles/shared.js'
import { icon } from '../components/icons.js'

interface HealthView {
  text: string
  tone: 'ok' | 'bad' | 'pending' | 'none'
}

@customElement('ak-program-detail')
export class AkProgramDetail extends LitElement {
  @property() app = ''
  @property() program = ''

  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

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

  /**
   * `ak dev` host: no standalone removal and no log capture (the server 404s
   * the log endpoint). Lifecycle controls and custom actions stay
   * (add-dev-webui 7.2).
   */
  private get devMode(): boolean {
    return this.consoleState.mode === 'dev'
  }

  /** The shared floating action menu rendered at the end of the template. */
  @query('ak-action-menu') private menu!: AkActionMenu
  /** The shared confirmation layer for standalone-program removal (D5). */
  @query('ak-confirm') private confirm!: AkConfirm
  @state() private notice: { ok: boolean; text: string } | null = null
  @state() private removing = false
  /**
   * The log-rate window the panel's rate value reflects (the same persisted
   * preference the program tables use; the four-window bars always show all
   * four, so the detail page needs no selector of its own).
   */
  @state() private rateWindow: RateWindowS = loadRateWindowS()

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      flex: 1;
      min-height: 0;
      overflow-y: auto;
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-3);
      /* Horizontal padding belongs to ak-app main alone (shell alignment). */
      padding: var(--ak-space-4) 0;
      box-sizing: border-box;
    }
    /* Title row: breadcrumb / name / badge / actions. */
    header {
      display: flex;
      align-items: center;
      gap: var(--ak-space-3);
      flex-wrap: wrap;
      min-width: 0;
    }
    .crumb {
      flex: 0 0 auto;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-md);
      text-decoration: none;
      max-width: 28ch;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .crumb:hover {
      color: var(--ak-accent-hover);
      text-decoration: underline;
      text-underline-offset: 3px;
    }
    .crumb-sep {
      flex: 0 0 auto;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-md);
    }
    /* Backoff delay beside the badge, not inside it (webui-ui: 状态展示). */
    .backoff-note {
      flex: 0 0 auto;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      white-space: nowrap;
    }
    /* Program description (program_desc, falling back to the owning app's
       description), one quiet line under the header. */
    .desc {
      margin: 0;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      white-space: pre-wrap;
      overflow-wrap: anywhere;
    }
    /* Same page-title step as the dashboard and app overview: sibling views
       must compute the same title size (webui-visual-system: 收敛的排版尺度). */
    h1 {
      margin: 0;
      min-width: 0;
      font-size: var(--ak-fs-lg);
      font-weight: 650;
      letter-spacing: -0.015em;
      color: var(--ak-text-bright);
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .head-actions {
      margin-left: auto;
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      flex-wrap: wrap;
    }
    /* Removal entry for a standalone record: same control height and radius
       as every other button (webui-visual-system: 控件同高). */
    .btn {
      display: inline-flex;
      align-items: center;
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-3);
      box-sizing: border-box;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      font: inherit;
      font-size: var(--ak-fs-sm);
      cursor: pointer;
    }
    .btn:hover:not(:disabled) {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .btn-danger {
      border-color: var(--ak-status-failed-border, #b91c1c);
      background: transparent;
      color: var(--ak-status-failed, #ef4444);
    }
    .btn-danger:hover:not(:disabled) {
      background: color-mix(in srgb, var(--ak-status-failed, #ef4444) 12%, transparent);
    }
    .btn:disabled {
      opacity: 0.5;
      cursor: not-allowed;
    }
    /* The single row-tail trigger; it matches the top bar's control height so the
       rows never look staggered. The action colours live inside the menu. */
    .op-trigger {
      display: inline-flex;
      align-items: center;
      height: var(--ak-control-h);
      min-width: 36px;
      padding: 0 var(--ak-space-3);
      box-sizing: border-box;
      font: inherit;
      font-size: var(--ak-fs-md);
      line-height: 1;
      letter-spacing: 0.08em;
      border-radius: var(--ak-radius-sm);
      border: 1px solid var(--ak-border);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      cursor: pointer;
      transition:
        background var(--ak-dur) var(--ak-ease),
        border-color var(--ak-dur) var(--ak-ease);
    }
    .op-trigger:hover {
      border-color: var(--ak-border-strong);
      background: var(--ak-surface-3);
    }
    .op-trigger:focus-visible {
      outline: var(--ak-focus-ring, 1px solid var(--ak-accent-strong));
      outline-offset: 1px;
    }
    .notice {
      padding: var(--ak-space-2) var(--ak-space-3);
      border-radius: var(--ak-radius-md);
      border: 1px solid var(--ak-border);
      background: var(--ak-surface);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      white-space: pre-wrap;
    }
    /* Notice tone lives in the border: the text keeps the regular token so
       it clears 4.5:1 in both themes (webui-visual-system: 文字对比度). */
    .notice[data-tone='ok'] {
      border-color: var(--ak-status-done-border);
    }
    .notice[data-tone='bad'],
    .notice[data-tone='fatal'] {
      border-color: var(--ak-status-failed-border);
    }
    .notice[data-tone='fatal'] strong {
      color: var(--ak-status-failed);
    }
    /* Metrics panel (webui-ui: 进程详情 — 指标面板): the four facts on row 1,
       then CPU / 内存 / 日志速率 each with the last five minutes' trend, the
       log rate spanning the two free columns. Every cell keeps its content
       height — the log viewer alone takes the remaining height (指标条不被
       压缩). */
    .metrics {
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      margin: 0;
      padding: 0;
      list-style: none;
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-1);
      overflow: hidden;
    }
    .metrics > li {
      display: flex;
      flex-direction: column;
      gap: 2px;
      min-width: 0;
      padding: var(--ak-space-2) var(--ak-space-3);
      border-right: 1px solid var(--ak-border);
      border-bottom: 1px solid var(--ak-border);
    }
    /* The grid's last column and last row carry no trailing rule. */
    .metrics > li:nth-child(4n) {
      border-right: none;
    }
    .metrics > li:nth-child(n + 5) {
      border-bottom: none;
    }
    .metrics > li.rate {
      grid-column: span 2;
      border-right: none;
    }
    /* A trend sits under its value; the sparkline is decorative, the value
       above it stays the readable channel (webui-visual-system: 图标体系). */
    .metrics ak-sparkline {
      margin-top: var(--ak-space-1);
    }
    /* Metric labels: sm step, secondary colour, no upper-casing — except the
       universal abbreviations (PID, CPU), which are written in caps already. */
    .metrics .k {
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
      white-space: nowrap;
    }
    .metrics .v {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      min-width: 0;
      font-size: var(--ak-fs-md);
      color: var(--ak-text-bright);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .metrics .dot {
      flex: 0 0 auto;
      width: 6px;
      height: 6px;
      border-radius: 50%;
      background: var(--ak-status-dormant);
    }
    .metrics .v[data-tone='ok'] .dot {
      background: var(--ak-status-done);
    }
    .metrics .v[data-tone='bad'] .dot {
      background: var(--ak-status-failed);
    }
    .metrics .v[data-tone='pending'] .dot {
      background: var(--ak-status-working);
    }
    /* No health signal when the process is not up. */
    .metrics .v[data-tone='none'] .dot {
      display: none;
    }
    /* Log rate: both streams stay readable beside the four-window bars
       (webui-ui: 详情页四窗口对比). */
    .metrics .rate-values {
      display: inline-flex;
      flex-wrap: wrap;
      gap: var(--ak-space-1) var(--ak-space-2);
      overflow: visible;
      white-space: normal;
    }
    .metrics .stream {
      display: inline-flex;
      align-items: baseline;
      gap: var(--ak-space-1);
      font-variant-numeric: tabular-nums;
    }
    .metrics .stream-k {
      font-size: var(--ak-fs-xs);
      color: var(--ak-text-dim);
    }
    /* Mono command block: no wrapping, scrolls horizontally on its own so the
       page never gains a horizontal scrollbar. */
    .command {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-1);
      padding: var(--ak-space-2) var(--ak-space-3);
      background: var(--ak-well);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      min-width: 0;
    }
    .cmd-row {
      display: flex;
      align-items: baseline;
      gap: var(--ak-space-3);
      min-width: 0;
    }
    .cmd-row .k {
      flex: 0 0 6em;
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
    }
    .cmd-row code {
      flex: 1;
      min-width: 0;
      overflow-x: auto;
      white-space: pre;
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text);
    }
    /* Declared custom actions (webui-ui: 声明动作的程序显示动作区): name +
       command + timeout per row, between the command block and the log
       viewer. Absent for programs that declare none. */
    .actions {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-2);
      padding: var(--ak-space-3);
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-1);
      min-width: 0;
    }
    /* The section heading is ordinary secondary text — its own label, not a
       column caption (design D7: 只动取值). */
    .actions .k {
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
    }
    .action-list {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-1);
      margin: 0;
      padding: 0;
      list-style: none;
      min-width: 0;
    }
    .action-run {
      display: flex;
      align-items: center;
      gap: var(--ak-space-2);
      width: 100%;
      min-height: var(--ak-control-h);
      box-sizing: border-box;
      min-width: 0;
      padding: var(--ak-space-1) var(--ak-space-3);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      background: var(--ak-surface-2);
      color: var(--ak-text);
      font: inherit;
      text-align: left;
      cursor: pointer;
    }
    .action-run:hover:not(:disabled) {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .action-run:focus-visible {
      outline: var(--ak-focus-ring, 1px solid var(--ak-accent-strong));
      outline-offset: 1px;
    }
    .action-run:disabled {
      opacity: 0.6;
      cursor: default;
    }
    .action-name {
      flex: 0 0 auto;
      font-weight: 600;
      color: var(--ak-text-bright);
    }
    .action-command {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
    }
    /* Both annotations are explanatory text: never below the sm step and
       never the weakest colour (webui-visual-system: 文字对比度与标签语言). */
    .action-timeout {
      flex: 0 0 auto;
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
      font-variant-numeric: tabular-nums;
    }
    .action-state {
      flex: 0 0 auto;
      font-size: var(--ak-fs-sm);
      color: var(--ak-accent);
    }
    /* Only the log viewer participates in shrinking: every other block keeps
       the height its content needs (webui-ui: 指标条不被压缩). The metrics
       strip has overflow: hidden, which zeroes its automatic minimum size in
       a flex column — without this it becomes the one block that gets
       clipped. Specificity note (design D1): ":host > *" is (0,1,0) and
       would beat "ak-log-viewer" (0,0,1), so the log viewer's
       remaining-height rule is spelled with ":host >" as well; otherwise it
       grows to its content height instead of filling the rest of the page. */
    :host > *:not(ak-log-viewer) {
      flex: 0 0 auto;
    }
    :host > ak-log-viewer {
      /* flex-basis 0: the viewer does not size to its content; 260px is the
         floor before the page itself scrolls (webui-ui: 日志占满剩余高度). */
      flex: 1 1 0;
      min-height: 260px;
      min-width: 0;
    }
    .missing {
      padding: var(--ak-space-6);
      text-align: center;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-md);
    }
    /* ak dev replaces the log viewer: the host captures no program output,
       so the detail page says where to look instead (webui-ui: dev 日志说明). */
    .log-note {
      display: flex;
      flex-direction: column;
      gap: var(--ak-space-1);
      padding: var(--ak-space-4);
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-md);
    }
    .log-note strong {
      color: var(--ak-text-bright);
      font-weight: 600;
    }
    @media (max-width: 719.98px) {
      .metrics {
        grid-template-columns: repeat(2, minmax(0, 1fr));
      }
      .metrics > li {
        border-right: 1px solid var(--ak-border);
        border-bottom: 1px solid var(--ak-border);
      }
      .metrics > li:nth-child(even) {
        border-right: none;
      }
      .metrics > li.rate {
        grid-column: span 2;
      }
      .metrics > li:last-child {
        border-bottom: none;
      }
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.console = new ConsoleController(this, this.store)
    // Right-click anywhere on the page opens the same action menu
    // (webui-ui: 单程序控制 — 页面任意处右键).
    this.addEventListener('contextmenu', this.onPageContextmenu)
  }

  disconnectedCallback(): void {
    this.removeEventListener('contextmenu', this.onPageContextmenu)
    super.disconnectedCallback()
  }

  private onPageContextmenu = (e: MouseEvent): void => {
    const p = this.info
    if (!p) return
    e.preventDefault()
    if (!hasMenuActions(p)) return
    this.menu?.openFor(p, e.clientX, e.clientY)
  }

  private onTriggerClick(e: MouseEvent): void {
    const p = this.info
    if (!p) return
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
    this.menu?.openFor(p, rect.left, rect.bottom + 4, e.currentTarget as HTMLElement)
  }

  /**
   * A custom-action row opens the shared overlay directly on its confirm
   * step, anchored to the clicked button (design D1) — the detail page never
   * builds a second confirm surface.
   */
  private onActionClick(e: MouseEvent, p: ProgramInfo, action: string): void {
    if (this.store.isActionRunning(p.name, action)) return
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
    this.menu?.openForAction(p, action, rect.left, rect.bottom + 4, e.currentTarget as HTMLElement)
  }

  /** Feedback rides the page's existing notice strip (design D2). */
  private onActionResult = (e: Event): void => {
    const { ok, text } = (e as CustomEvent<ProgramActionResultDetail>).detail
    this.notice = { ok, text }
  }

  /**
   * The dismiss click that closed the action menu must not also follow the
   * breadcrumb back to the app view (design D2: 防伪事件穿透). Modified
   * clicks keep their browser behaviour; the shell's own interceptor skips
   * default-prevented events.
   */
  private onCrumbClick = (e: MouseEvent): void => {
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
    if (this.menu && (this.menu.isOpen || this.menu.wasRecentlyClosed())) {
      e.preventDefault()
    }
  }

  private get info(): ProgramInfo | null {
    return (
      this.consoleState.doc?.programs.find(
        (p) => p.app === this.app && p.name === this.program,
      ) ?? null
    )
  }

  /** Health is meaningful only while the process is up (webui-ui: 进程详情). */
  private healthOf(p: ProgramInfo): HealthView {
    if (p.state !== 'running' && p.state !== 'starting') {
      return { text: '—', tone: 'none' }
    }
    if (p.unhealthy) return { text: '异常', tone: 'bad' }
    if (p.health_confirmed) return { text: '正常', tone: 'ok' }
    return { text: '待确认', tone: 'pending' }
  }

  private renderHeadActions() {
    const p = this.info
    if (!p) return nothing
    const standalone = p.app === '' && !this.devMode
    // No resident button group: one row-tail trigger opens the shared menu
    // (webui-ui: 单程序控制 — MUST NOT 再渲染常驻按钮组). A program with no
    // menu at all (stopping, no declared actions): no trigger, no empty menu.
    const canAct = hasMenuActions(p)
    if (!standalone && !canAct) return nothing
    return html`
      <span class="head-actions">
        ${standalone
          ? html`<button
              class="btn btn-danger"
              data-kind="remove"
              ?disabled=${this.removing}
              title="移除散装程序（不会自动停止程序；运行中的程序会阻止移除）"
              @click=${(e: Event) => this.onRemoveProgram(e.currentTarget as HTMLElement)}
            >
              ${this.removing ? '移除中…' : '移除程序'}
            </button>`
          : nothing}
        ${canAct
          ? html`<button
              class="op-trigger"
              aria-haspopup="menu"
              aria-label=${`程序 ${p.name} 操作菜单`}
              title="操作菜单"
              @click=${this.onTriggerClick}
            >
              ${icon('more')}
            </button>`
          : nothing}
      </span>
    `
  }

  /**
   * Remove a standalone record through the Web endpoint. Confirmation states
   * the deletion boundary honestly: only the `adhoc/` registration record is
   * deleted, logs are untouched, and nothing is stopped for the user — a live
   * program makes the daemon refuse with a 409 naming the stop-first remedy.
   * On success the record is gone immediately (no apply) and the page leaves
   * for the dashboard.
   */
  private onRemoveProgram(trigger: HTMLElement): void {
    const p = this.info
    if (!p || p.app !== '' || this.removing) return
    const rect = trigger.getBoundingClientRect()
    this.confirm.open({
      kind: 'remove-program',
      title: `移除散装程序「${p.name}」？`,
      details: [
        `将删除其注册记录（app_dir/adhoc/${p.name}.toml）；日志文件不受影响。`,
        `移除不会自动停止任何程序；运行中的程序会阻止移除（请先执行 ak stop ${p.name}）。`,
      ],
      confirmLabel: '移除程序',
      tone: 'danger',
      x: rect.left,
      y: rect.bottom + 4,
      trigger,
    })
  }

  private onConfirm = (e: Event): void => {
    const { request } = (e as CustomEvent<ConfirmOutcomeDetail>).detail
    if (request.kind === 'remove-program') void this.runRemoveProgram()
  }

  private async runRemoveProgram(): Promise<void> {
    const p = this.info
    if (!p || p.app !== '' || this.removing) return
    this.removing = true
    this.notice = null
    try {
      const r = await this.store.removeProgram(p.name)
      // The detail page is about to unmount; carry the message across the
      // navigation (the daemon's result already says no apply is needed).
      this.store.setFlash(r.result, true)
      navigate('/')
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e)
      this.notice = { ok: false, text: msg }
    } finally {
      this.removing = false
    }
  }

  /** `w1` / `w10` / `w60` / `w300` for the selected rate window. */
  private get rateKey(): 'w1' | 'w10' | 'w60' | 'w300' {
    switch (this.rateWindow) {
      case 1:
        return 'w1'
      case 60:
        return 'w60'
      case 300:
        return 'w300'
      default:
        return 'w10'
    }
  }

  /**
   * The metrics panel (webui-ui: 进程详情 — 指标面板): the four facts on the
   * first row, then CPU, memory and the log rate each with the last five
   * minutes' trend; the log-rate cell also carries the four-window bars
   * (webui-ui: 详情页四窗口对比).
   *
   * Every trend reads the daemon's retained window through the store; a
   * program with no samples renders `ak-sparkline`'s placeholder — never a
   * flat zero line (webui-ui: 无历史显示占位).
   */
  private renderMetrics(p: ProgramInfo) {
    const health = this.healthOf(p)
    const series = this.store.metricsFor?.(p.name) ?? null
    const key = this.rateKey
    const outRate = p.log_rate.out[key] ?? null
    const errRate = p.log_rate.err[key] ?? null
    return html`<ul class="metrics" aria-label="运行指标">
      <li class="fact">
        <span class="k">PID</span>
        <span class="v">${p.pid ?? '—'}</span>
      </li>
      <li class="fact">
        <span class="k">运行时长</span>
        <span class="v">${formatUptime(p.uptime_secs)}</span>
      </li>
      <li class="fact">
        <span class="k">退出 / 重启</span>
        <span class="v">${p.total_exits}</span>
      </li>
      <li class="fact">
        <span class="k">健康</span>
        <span class="v" data-tone=${health.tone}>
          <span class="dot" aria-hidden="true"></span>${health.text}
        </span>
      </li>
      <li class="trend" data-metric="cpu">
        <span class="k">CPU</span>
        <span class="v">${formatPercent(p.cpu_percent)}</span>
        <ak-sparkline
          variant="large"
          .values=${series?.cpu ?? []}
          .ts=${series?.ts ?? []}
        ></ak-sparkline>
      </li>
      <li class="trend" data-metric="mem">
        <span class="k">内存</span>
        <span class="v">${formatBytes(p.mem_bytes)}</span>
        <ak-sparkline
          variant="large"
          .values=${series?.mem ?? []}
          .ts=${series?.ts ?? []}
        ></ak-sparkline>
      </li>
      <li class="trend rate" data-metric="log">
        <span class="k">日志速率</span>
        <span class="v rate-values">
          <span class="stream" data-stream="out"
            ><span class="stream-k">输出</span>${formatRate(outRate)}</span
          >
          <span class="stream" data-stream="err"
            ><span class="stream-k">错误</span>${formatRate(errRate)}</span
          >
        </span>
        <ak-sparkline
          variant="large"
          .values=${series?.out ?? []}
          .ts=${series?.log_ts ?? []}
        ></ak-sparkline>
        <ak-rate-bars .rates=${p.log_rate}></ak-rate-bars>
      </li>
    </ul>`
  }

  private renderCommand(p: ProgramInfo) {
    const command = [p.command, ...p.args].filter(Boolean).join(' ')
    return html`<div class="command">
      <div class="cmd-row">
        <span class="k">命令</span>
        <code title=${command || '—'}>${command || '—'}</code>
      </div>
      <div class="cmd-row">
        <span class="k">工作目录</span>
        <code title=${p.work_dir || '（继承守护进程）'}>${p.work_dir || '（继承守护进程）'}</code>
      </div>
    </div>`
  }

  /**
   * The resident custom-action section (webui-ui: 声明动作的程序显示动作区):
   * one row per declared action with its name, command and timeout. Clicking
   * a row opens the shared overlay directly on the confirm step. Not
   * rendered when the program declares no actions, so the information flow
   * (and the log viewer's remaining height) is unchanged.
   */
  private renderCustomActions(p: ProgramInfo) {
    // Projection order (the daemon sorts by name): never re-sorted here.
    const actions: ProgramActionInfo[] = p.actions ?? []
    if (actions.length === 0) return nothing
    return html`<section class="actions" aria-label="自定义动作">
      <span class="k">自定义动作</span>
      <ul class="action-list">
        ${actions.map((a) => {
          const running = this.store.isActionRunning(p.name, a.name)
          return html`<li>
            <button
              class="action-run"
              data-kind="action"
              data-action=${a.name}
              ?disabled=${running}
              title=${`执行 ${a.name}：${a.command}（超时 ${a.timeout}s）`}
              aria-label=${`执行动作 ${p.name}.${a.name}`}
              @click=${(e: MouseEvent) => this.onActionClick(e, p, a.name)}
            >
              <span class="action-name">${a.name}</span>
              <code class="action-command">${a.command}</code>
              <span class="action-timeout">超时 ${a.timeout}s</span>
              <span class="action-state">${running ? '执行中…' : '执行'}</span>
            </button>
          </li>`
        })}
      </ul>
    </section>`
  }

  render() {
    const p = this.info
    if (!p) {
      return html`<div class="missing">程序 ${this.program} 不存在（可能已被移除）</div>`
    }
    // Backoff delay: secondary text beside the badge so the pill (and its
    // width) stays independent of the countdown.
    const backoff =
      p.state === 'backoff' && Number.isFinite(p.restart_backoff) && p.restart_backoff > 0
        ? `${p.restart_backoff}s 后重启`
        : ''
    const lastExit = formatLastExit(p)
    const description = p.program_desc ?? p.description
    return html`
      <header>
        ${this.app
          ? html`<a
              class="crumb"
              href=${`/app/${encodeURIComponent(this.app)}`}
              title=${`返回 ${this.app} 概况`}
              @click=${this.onCrumbClick}
              >${this.app}</a
            >`
          : html`<span class="crumb" title="散装程序（无应用归属）">散装程序</span>`}
        <span class="crumb-sep" aria-hidden="true">/</span>
        <h1>${p.name}</h1>
        <ak-status-badge slug=${p.state} label=${stateLabel(p.state)}></ak-status-badge>
        ${backoff ? html`<span class="backoff-note" title=${backoff}>${backoff}</span>` : nothing}
        ${this.renderHeadActions()}
      </header>
      ${description ? html`<p class="desc">${description}</p>` : nothing}
      ${this.notice
        ? html`<div
            class="notice"
            data-tone=${this.notice.ok ? 'ok' : 'bad'}
            role=${this.notice.ok ? 'status' : 'alert'}
          >
            ${this.notice.text}
          </div>`
        : nothing}
      ${this.renderMetrics(p)} ${this.renderCommand(p)} ${this.renderCustomActions(p)}
      ${p.fatal_reason
        ? html`<div class="notice" data-tone="fatal" role="alert">
            <strong>故障</strong>：${p.fatal_reason}
          </div>`
        : nothing}
      ${lastExit
        ? html`<div class="notice" data-tone="info">上次退出：${lastExit}</div>`
        : nothing}
      ${this.devMode
        ? html`<div class="log-note" role="note" aria-label="日志说明">
            <strong>dev 模式不采集程序输出，请在终端查看。</strong>
          </div>`
        : html`<ak-log-viewer .program=${this.program}></ak-log-viewer>`}
      <ak-action-menu
        .store=${this.store}
        @program-action-result=${this.onActionResult}
      ></ak-action-menu>
      <ak-confirm @ak-confirm=${this.onConfirm}></ak-confirm>
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-program-detail': AkProgramDetail
  }
}
