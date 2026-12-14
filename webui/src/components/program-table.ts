/**
 * Shared program table (webui-ui: 全局程序总览 / App 概况 / 列表行快捷操作).
 *
 * Presentational and dependency-light: the caller supplies the rows (already
 * scoped/sorted), the optional `groups` view for the dashboard's single
 * grouped table, and which programs carry a pending change; the component
 * owns the column grid, number alignment, fatal styling, the log-rate window
 * switch in its title bar and the row-tail trigger that opens the shared
 * `ak-action-menu` (row right-click opens the same menu — webui-ui: 列表行
 * 快捷操作).
 *
 * One component for both places is the point (design D6/D1): column widths,
 * placeholders and status rendering cannot drift between the dashboard and
 * an app's overview. The column grid is shared (`program-columns.ts`), so
 * both routes resolve the same boundaries.
 *
 * Hooks kept deliberately stable for e2e: rows carry `data-app`,
 * `data-program`, `data-status` and `data-fatal`; group title rows carry
 * `.group-row` + `data-group`; the pending marker keeps the `.changed-mark`
 * class; the menu trigger keeps `.op-trigger` + `data-program`.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, query, state } from 'lit/decorators.js'
import { isStandalone, type ProgramInfo } from '../lib/types.js'
import {
  formatBytes,
  formatPercent,
  formatRate,
  formatUptime,
  formatWindow,
  stateLabel,
} from '../lib/format.js'
import {
  RATE_WINDOW_CHOICES_S,
  loadRateWindowS,
  saveRateWindowS,
  type RateWindowS,
} from '../lib/prefs.js'
import { consoleStore, type ConsoleStore } from '../lib/store.js'
import {
  AkActionMenu,
  hasMenuActions,
  type MenuToggleDetail,
  type ProgramActionResultDetail,
} from './action-menu.js'
import './action-menu.js'
import './status-badge.js'
import { PROGRAM_COLUMNS } from './program-columns.js'
import { scrollbarStyles } from '../styles/shared.js'
import { icon } from './icons.js'
import type { AkSelect, ControlOption } from './controls.js'
import './controls.js'

/** Log-rate window options, in the order the table title bar renders them. */
const RATE_OPTIONS: ControlOption[] = RATE_WINDOW_CHOICES_S.map((s) => ({
  value: String(s),
  label: formatWindow(s),
}))

export interface ProgramSelectDetail {
  app: string
  program: string
}

/**
 * One dashboard group: the app's name (empty for the standalone section),
 * its declared description (hover only) and its rows in display order.
 */
export interface ProgramGroup {
  app: string
  desc?: string | null
  programs: ProgramInfo[]
}

@customElement('ak-program-table')
export class AkProgramTable extends LitElement {
  /** Rows to render, in the order the caller wants them shown. */
  @property({ type: Array }) programs: ProgramInfo[] = []
  /**
   * Grouped mode: one table, one `<tbody>` per group, a title row first
   * (webui-ui: 全局程序总览). When present, `programs` is ignored.
   */
  @property({ type: Array }) groups: ProgramGroup[] = []
  /** Programs carrying a pending (not-yet-applied) config change. */
  @property({ type: Array }) pending: string[] = []
  /** Row-tail quick actions; views may turn them off for a read-only table. */
  @property({ type: Boolean }) actions = true
  @property() heading = ''
  /** Weak secondary text beside the heading (the app id, when a display name
      is declared). Empty renders the heading alone. */
  @property() headingSecondary = ''
  /** Heading hover title (defaults to the heading itself). */
  @property() headingTitle = ''
  @property() caption = ''
  @property() emptyText = '暂无程序'

  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  /** Rate window lives in this table's title bar (design D5). */
  @state() private rateWindow: RateWindowS = loadRateWindowS()

  /** The shared floating action menu rendered at the end of the template. */
  @query('ak-action-menu') private menu!: AkActionMenu
  @state() private feedback: { ok: boolean; text: string } | null = null

  /** The rate window is window-wide; every surface mirrors the shared choice (webui-ui: 切换即时对全部列表生效). */
  private onExternalRate = (e: Event): void => {
    const value = (e as CustomEvent<RateWindowS>).detail
    if (!RATE_WINDOW_CHOICES_S.includes(value)) return
    this.rateWindow = value
  }

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      display: block;
      min-width: 0;
    }
    .panel {
      background: var(--ak-surface);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg);
      box-shadow: var(--ak-shadow-1);
      overflow: hidden;
      min-width: 0;
    }
    .table-head {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: var(--ak-space-3);
      flex-wrap: wrap;
      padding: var(--ak-space-3) var(--ak-space-4);
      border-bottom: 1px solid var(--ak-border);
    }
    .titles {
      display: flex;
      align-items: baseline;
      gap: var(--ak-space-2);
      min-width: 0;
    }
    .table-title {
      margin: 0;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-size: var(--ak-fs-lg);
      font-weight: 600;
      color: var(--ak-text-bright);
    }
    .table-title .secondary {
      margin-left: var(--ak-space-2);
      font-size: var(--ak-fs-sm);
      font-weight: 500;
      color: var(--ak-text-dim);
    }
    .caption {
      flex: 0 0 auto;
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      font-variant-numeric: tabular-nums;
    }
    .tools {
      display: flex;
      align-items: center;
      gap: var(--ak-space-3);
      margin-left: auto;
      flex-wrap: wrap;
    }
    .rate {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
      white-space: nowrap;
    }
    .rate select {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      font: inherit;
    }
    .table-feedback {
      display: flex;
      align-items: flex-start;
      gap: var(--ak-space-2);
      padding: var(--ak-space-2) var(--ak-space-4);
      font-size: var(--ak-fs-sm);
      color: var(--ak-text-dim);
      border-bottom: 1px solid var(--ak-border);
      white-space: pre-wrap;
    }
    .table-feedback[data-error='true'] {
      color: var(--ak-status-failed);
      background: var(--ak-status-failed-bg);
    }
    /* Wide tables scroll inside their own container, never the page
       (webui-visual-system: 长文本与溢出). */
    .table-scroll {
      overflow-x: auto;
      min-width: 0;
    }
    table {
      width: 100%;
      min-width: var(--ak-table-min, 1100px);
      /* Fixed layout + the shared <colgroup> is what keeps every group's
         column boundaries identical (webui-visual-system: 程序表列宽跨路由
         一致). Content can no longer widen a column. */
      table-layout: fixed;
      border-collapse: collapse;
      /* Cell text is body copy: the md step, never below it. */
      font-size: var(--ak-fs-md);
    }
    th,
    td {
      text-align: left;
      padding: var(--ak-space-2) var(--ak-space-3);
      border-bottom: 1px solid var(--ak-border);
      white-space: nowrap;
      vertical-align: middle;
    }
    /* Table headers are explanatory text: the sm step, secondary colour, no
       upper-casing or letter-spacing (webui-visual-system: 文字对比度与标签语言). */
    th {
      font-size: var(--ak-fs-sm);
      font-weight: 600;
      color: var(--ak-text-dim);
      background: var(--ak-surface-2);
    }
    /* Every row keeps its divider, including the last one: the panel clips
       the bottom edge anyway, and equal dividers are what keeps all rows the
       same height (webui-visual-system: 行高统一). */
    tbody tr:last-child td {
      border-bottom: 1px solid var(--ak-border);
    }
    /* Dense data density (design D8): one 28px band per row, the same as a
       sidebar node. A long status reason still wraps inside its capped column
       and may grow that one row; everything else stays on the band. */
    tbody td {
      height: var(--ak-row-h, 28px);
      padding-top: 0;
      padding-bottom: 0;
    }
    tbody tr {
      cursor: pointer;
      transition: background var(--ak-dur) var(--ak-ease);
    }
    tbody tr:hover {
      background: var(--ak-surface-2);
    }
    tbody tr:focus-within {
      background: var(--ak-surface-2);
    }
    /* Fatal keeps a leading marker + badge; every other state is told by its
       badge alone and all row backgrounds stay identical
       (webui-visual-system: 状态的颜色与形状分工). */
    tr[data-fatal='true'] td:first-child {
      box-shadow: inset 3px 0 0 var(--ak-status-failed);
    }
    td.num,
    th.num {
      text-align: right;
      font-variant-numeric: tabular-nums;
    }
    .name-cell {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      min-width: 0;
    }
    .name-cell a {
      color: var(--ak-text-bright);
      font-weight: 600;
      text-decoration: none;
      max-width: 32ch;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .name-cell a:hover {
      color: var(--ak-accent-hover);
    }
    /* Group title row: the app identity lives here, so no row carries a
       redundant app column (webui-ui: 不渲染冗余应用列). A title row is not
       a row target — no pointer cursor, no hover fill. */
    tbody tr.group-row {
      cursor: default;
    }
    tbody tr.group-row:hover {
      background: transparent;
    }
    .group-row th {
      padding: var(--ak-space-3) var(--ak-space-3);
      font-size: var(--ak-fs-md);
      font-weight: 600;
      color: var(--ak-text-bright);
      background: var(--ak-surface-2);
      border-bottom: 1px solid var(--ak-border);
    }
    .group-title {
      margin-right: var(--ak-space-2);
    }
    .group-count {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      font-weight: 500;
      font-variant-numeric: tabular-nums;
    }
    /* Status column: a hard cap, so a long reason wraps inside the column
       instead of pushing every other boundary (design D2 /
       webui-visual-system: 状态原因不撑宽状态列). */
    .status {
      max-width: var(--ak-col-status);
      white-space: normal;
    }
    /* The reason is ordinary secondary text — never the weakest level, never
       a smaller step than the row's own type. It wraps within the capped
       column, clamps at two lines and keeps the full text in the title
       attribute (webui-visual-system: 文字对比度与标签语言 / 长文本与溢出). */
    .status .note {
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      margin-top: var(--ak-space-1);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      white-space: normal;
      overflow: hidden;
      overflow-wrap: anywhere;
    }
    .changed-mark {
      flex: 0 0 auto;
      padding: 1px var(--ak-space-2);
      border-radius: var(--ak-radius-full);
      font-size: var(--ak-fs-xs);
      font-weight: 700;
      letter-spacing: 0.04em;
      background: color-mix(in srgb, var(--ak-accent-strong) 22%, transparent);
      color: var(--ak-text-bright);
    }
    /* Reserved action column: the trigger is always in the layout, only its
       visibility follows hover/focus, so rows never widen on hover. */
    th.ops,
    td.ops {
      width: 56px;
      padding-left: 0;
      text-align: right;
    }
    /* The trigger is always visible. Its weakened default state is a colour
       value (dim), never opacity — a translucent glyph would fall below the
       3:1 non-text contrast floor (webui-visual-system: 图标与控件的非文字
       对比度). Row hover / keyboard focus strengthen the foreground colour.
       The column width is reserved, so neither state moves the columns. */
    .row-actions {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-1);
    }
    tbody tr:hover .op-trigger,
    tbody tr:focus-within .op-trigger {
      color: var(--ak-text);
    }
    /* The single row-tail trigger (webui-ui: 列表行快捷操作) — it opens the shared
       action menu; the destructive confirm lives inside the menu now. */
    .op-trigger {
      /* A 24px hit target inside the 28px row, so the trigger never grows the
         row past the density band (design D8: 行内触发按钮 ≥ 24px). */
      height: 24px;
      min-width: 24px;
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm);
      background: var(--ak-surface-2);
      color: var(--ak-text-dim);
      font: inherit;
      font-size: var(--ak-fs-md);
      line-height: 1;
      letter-spacing: 0.08em;
      cursor: pointer;
      transition:
        color var(--ak-dur) var(--ak-ease),
        border-color var(--ak-dur) var(--ak-ease);
    }
    .op-trigger:hover {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .op-trigger:focus-visible {
      outline: var(--ak-focus-ring, 1px solid var(--ak-accent-strong));
      outline-offset: 1px;
    }
    .empty-cell {
      padding: var(--ak-space-8) var(--ak-space-4);
      text-align: center;
      color: var(--ak-text-dim);
      white-space: normal;
    }
  `

  /** Log rates only exist while the process runs; stopped rows read "—". */
  private rateOf(p: ProgramInfo, stream: 'out' | 'err'): number | null {
    if (p.state !== 'running' && p.state !== 'starting') return null
    const r = p.log_rate[stream]
    switch (this.rateWindow) {
      case 1:
        return r.w1
      case 60:
        return r.w60
      case 300:
        return r.w300
      default:
        return r.w10
    }
  }

  /** Uptime is only meaningful while the process is actually up. */
  private uptimeOf(p: ProgramInfo): string {
    const live = p.state === 'running' || p.state === 'starting'
    return live ? formatUptime(p.uptime_secs) : '—'
  }

  /**
   * Backoff delay as secondary text beside the badge (webui-ui: 状态展示 /
   * backoff 状态可见). Kept out of the pill so the status column's width does
   * not jump between states; a missing/zero value renders nothing.
   */
  private backoffNote(p: ProgramInfo): string | null {
    if (p.state !== 'backoff') return null
    if (!Number.isFinite(p.restart_backoff) || p.restart_backoff <= 0) return null
    return `${p.restart_backoff}s 后重启`
  }

  /** A standalone record has no app segment in its detail route. */
  private detailPath(p: ProgramInfo): string {
    if (isStandalone(p)) return `/program/${encodeURIComponent(p.name)}`
    return `/app/${encodeURIComponent(p.app)}/program/${encodeURIComponent(p.name)}`
  }

  private emitSelect(p: ProgramInfo): void {
    this.dispatchEvent(
      new CustomEvent<ProgramSelectDetail>('program-select', {
        detail: { app: p.app, program: p.name },
        bubbles: true,
        composed: true,
      }),
    )
  }

  /**
   * The menu's document-level pointerdown capture closes it before the click
   * dispatches, so `isOpen` is already false by the time a row click arrives.
   * A click within the recent-close window is the dismissal gesture itself and
   * must not ALSO navigate (design D2: 菜单打开时防伪事件穿透).
   */
  private menuClickThrough(): boolean {
    return !!this.menu && (this.menu.isOpen || this.menu.wasRecentlyClosed())
  }

  private onNameClick(e: MouseEvent, p: ProgramInfo): void {
    // Modified clicks keep the browser's new-tab/window behaviour.
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
    if (this.menuClickThrough()) return
    e.preventDefault()
    e.stopPropagation()
    this.emitSelect(p)
  }

  private onRowClick(e: MouseEvent, p: ProgramInfo): void {
    if (e.defaultPrevented) return
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
    const target = e.target as Element | null
    // Interactive children own their clicks (and must never bounce the user
    // into a detail page, webui-ui: 快捷操作不触发行导航).
    if (target?.closest('a, button, select, input')) return
    if (this.menuClickThrough()) return
    this.emitSelect(p)
  }

  /**
   * Row right-click opens the same menu the trigger button does
   * (webui-ui: 右键与行尾按钮打开同一菜单). The native context menu is suppressed
   * for the whole row; a state with no actions (stopping) has no menu to show.
   */
  private onRowContextmenu(e: MouseEvent, p: ProgramInfo): void {
    if (!this.actions) return
    e.preventDefault()
    if (!hasMenuActions(p)) return
    this.menu?.openFor(p, e.clientX, e.clientY)
  }

  private onTriggerClick(e: MouseEvent, p: ProgramInfo): void {
    // Anchor on the trigger button so the menu opens where the pointer is not
    // required to be; focus returns here on close (design D1).
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
    this.menu?.openFor(p, rect.left, rect.bottom + 4, e.currentTarget as HTMLElement)
  }

  /** The menu marks its row so a dismiss-click cannot double-fire a select. */
  private onMenuToggle = (e: Event): void => {
    const { open, program } = (e as CustomEvent<MenuToggleDetail>).detail
    for (const tr of this.renderRoot.querySelectorAll<HTMLElement>('tbody tr[data-program]')) {
      if (tr.dataset.program === program) {
        if (open) tr.setAttribute('data-menu-open', 'true')
        else tr.removeAttribute('data-menu-open')
      }
    }
  }

  /** The surface owns feedback visuals (webui-ui: 菜单操作失败有反馈). */
  private onActionResult = (e: Event): void => {
    const { ok, text } = (e as CustomEvent<ProgramActionResultDetail>).detail
    this.feedback = { ok, text }
  }

  private onRateChange(e: Event): void {
    const value = Number((e.target as AkSelect).value) as RateWindowS
    if (!RATE_WINDOW_CHOICES_S.includes(value)) return
    this.rateWindow = value
    saveRateWindowS(value)
    window.dispatchEvent(new CustomEvent<RateWindowS>('ak-rate-window', { detail: value }))
  }

  connectedCallback(): void {
    super.connectedCallback()
    window.addEventListener('ak-rate-window', this.onExternalRate)
    this.rateWindow = loadRateWindowS()
  }

  disconnectedCallback(): void {
    window.removeEventListener('ak-rate-window', this.onExternalRate)
    super.disconnectedCallback()
  }

  private renderActions(p: ProgramInfo) {
    if (!this.actions) return nothing
    // No menu for this program at all (stopping with no declared actions):
    // no trigger to open an empty menu with.
    if (!hasMenuActions(p)) return nothing
    return html`<span class="row-actions">
      <button
        class="op-trigger"
        data-program=${p.name}
        aria-haspopup="menu"
        aria-label=${`程序 ${p.name} 操作菜单`}
        title="操作菜单"
        @click=${(e: MouseEvent) => this.onTriggerClick(e, p)}
      >
        ${icon('more')}
      </button>
    </span>`
  }

  /** Total rows, so the caption is right in both modes. */
  private get rowCount(): number {
    if (this.groups.length > 0) {
      return this.groups.reduce((n, g) => n + g.programs.length, 0)
    }
    return this.programs.length
  }

  private renderRow(p: ProgramInfo, pending: Set<string>) {
    return html`<tr
      data-app=${p.app}
      data-program=${p.name}
      data-status=${p.state}
      data-fatal=${p.state === 'fatal'}
      @click=${(e: MouseEvent) => this.onRowClick(e, p)}
      @contextmenu=${(e: MouseEvent) => this.onRowContextmenu(e, p)}
    >
      <td class="name">
        <span class="name-cell">
          <a
            href=${this.detailPath(p)}
            title=${p.name}
            @click=${(e: MouseEvent) => this.onNameClick(e, p)}
            >${p.name}</a
          >
          ${pending.has(p.name)
            ? html`<span class="changed-mark">待应用</span>`
            : nothing}
        </span>
      </td>
      <td class="status">
        <ak-status-badge slug=${p.state} label=${stateLabel(p.state)}></ak-status-badge>
        ${this.backoffNote(p)
          ? html`<span class="note backoff-note" title=${this.backoffNote(p)!}
              >${this.backoffNote(p)}</span
            >`
          : nothing}
        ${p.wait_reason
          ? html`<span class="note" title=${p.wait_reason}>${p.wait_reason}</span>`
          : nothing}
        ${p.fatal_reason
          ? html`<span class="note" title=${p.fatal_reason}>${p.fatal_reason}</span>`
          : nothing}
      </td>
      <td class="num">${p.total_exits}</td>
      <td class="num">${this.uptimeOf(p)}</td>
      <td class="num">${formatPercent(p.cpu_percent)}</td>
      <td class="num">${formatBytes(p.mem_bytes)}</td>
      <td class="num">${formatRate(this.rateOf(p, 'out'))}</td>
      <td class="num">${formatRate(this.rateOf(p, 'err'))}</td>
      <td class="ops">${this.renderActions(p)}</td>
    </tr>`
  }

  private renderEmpty() {
    return html`<tr class="empty-row">
      <td class="empty-cell" colspan=${PROGRAM_COLUMNS.length}>${this.emptyText}</td>
    </tr>`
  }

  /**
   * Grouped body: one `<tbody>` per app with a title row first; the standalone
   * section is the group whose `app` is empty (title 「散装程序」, never a
   * forged app name).
   */
  private renderGroups(pending: Set<string>) {
    if (this.groups.length === 0) return html`<tbody>${this.renderEmpty()}</tbody>`
    return this.groups.map((g) => {
      const title = g.app || '散装程序'
      return html`<tbody data-group=${g.app || 'standalone'}>
        <tr
          class="group-row"
          title=${g.desc ? `${title} — ${g.desc}` : title}
        >
          <th colspan=${PROGRAM_COLUMNS.length}>
            <span class="group-title">${title}</span>
            <span class="group-count">${g.programs.length} 个程序</span>
          </th>
        </tr>
        ${g.programs.map((p) => this.renderRow(p, pending))}
      </tbody>`
    })
  }

  render() {
    const pending = new Set(this.pending)
    return html`<section class="panel">
      <div class="table-head">
        <div class="titles">
          ${this.heading
            ? html`<h2 class="table-title" title=${this.headingTitle || this.heading}>
                ${this.heading}${this.headingSecondary
                  ? html`<span class="secondary">${this.headingSecondary}</span>`
                  : nothing}
              </h2>`
            : nothing}
          <span class="caption">${this.caption || `${this.rowCount} 个程序`}</span>
        </div>
        <div class="tools">
          <ak-select
            class="rate-select"
            caption="速率窗口"
            label="日志速率窗口"
            .options=${RATE_OPTIONS}
            .value=${String(this.rateWindow)}
            @change=${this.onRateChange}
          ></ak-select>
        </div>
      </div>
      ${this.feedback
        ? html`<div
            class="table-feedback"
            data-error=${!this.feedback.ok}
            role=${this.feedback.ok ? 'status' : 'alert'}
          >
            ${this.feedback.text}
          </div>`
        : nothing}
      <div class="table-scroll">
        <table>
          <colgroup>
            ${PROGRAM_COLUMNS.map((c) =>
              c.width
                ? html`<col data-col=${c.key} style=${`width: ${c.width}`} />`
                : html`<col data-col=${c.key} />`,
            )}
          </colgroup>
          <thead>
            <tr>
              ${PROGRAM_COLUMNS.map(
                (c) =>
                  html`<th
                    class=${c.ops ? 'ops' : c.num ? 'num' : ''}
                    aria-label=${c.ops ? '快捷操作' : nothing}
                    data-col=${c.key}
                  >
                    ${c.label}
                  </th>`,
              )}
            </tr>
          </thead>
          ${this.groups.length > 0
            ? this.renderGroups(pending)
            : html`<tbody>
                ${this.programs.length === 0
                  ? this.renderEmpty()
                  : this.programs.map((p) => this.renderRow(p, pending))}
              </tbody>`}
        </table>
      </div>
      <ak-action-menu
        .store=${this.store}
        @menu-toggle=${this.onMenuToggle}
        @program-action-result=${this.onActionResult}
      ></ak-action-menu>
    </section>`
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-program-table': AkProgramTable
  }
}
