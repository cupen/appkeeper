/**
 * Sidebar two-level tree (webui-ui: 左侧两层导航): registered apps at the
 * top level, their declared programs below — including programs that never
 * started. Standalone records (`ak run` products) have no app parent, so they
 * are listed as top-level program nodes under a small section label
 * (add-standalone-programs D7). The selected node is highlighted; selection
 * navigates via the SPA router, so deep links and browser history work for
 * free.
 *
 * Status is carried by a 6px leading dot only — the name text stays neutral
 * (webui-visual-system: 状态的颜色与形状分工). The Chinese state word rides
 * along in `title` and `aria-label`, so the dot's colour is never the only
 * channel. Names are single-line with ellipsis; long names cannot grow the
 * row or push the program count out of its fixed trailing slot.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { navigate } from '../router.js'
import type { ProgramInfo } from '../lib/types.js'
import { stateLabel } from '../lib/format.js'
import { scrollbarStyles } from '../styles/shared.js'
import { icon } from './icons.js'

export interface TreeApp {
  name: string
  programs: ProgramInfo[]
}

@customElement('ak-console-tree')
export class AkConsoleTree extends LitElement {
  @property({ type: Array }) apps: TreeApp[] = []
  /** Standalone records: top-level program nodes, no app parent. */
  @property({ type: Array }) standalonePrograms: ProgramInfo[] = []
  /** Currently selected path segments (raw, still encoded). */
  @property() selectedApp = ''
  @property() selectedProgram = ''

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      display: block;
    }
    .app {
      margin: 0 0 var(--ak-space-2);
    }
    .app-link {
      display: flex;
      align-items: center;
      gap: var(--ak-space-2);
      /* Same 28px band as a program row: the tree and the tables read as one
         grid (webui-visual-system: 侧栏折叠与紧凑行 / 行高紧凑一致). */
      min-height: var(--ak-row-h, 28px);
      padding: 0 var(--ak-space-2);
      border-radius: var(--ak-radius-md);
      text-decoration: none;
      color: var(--ak-text-bright);
      font-weight: 600;
      font-size: var(--ak-fs-md, 14px);
      box-sizing: border-box;
    }
    .app-link:hover {
      background: var(--ak-surface-2);
    }
    .app-link[data-active='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover);
    }
    .app-link .name {
      flex: 1 1 auto;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    /* App node marker: an inline SVG panel glyph, never a text character
       (webui-visual-system: 图标体系). */
    .app-link .mark {
      display: inline-flex;
      flex: 0 0 auto;
      color: var(--ak-text-dim);
    }
    .app-link[data-active='true'] .mark {
      color: var(--ak-accent-hover);
    }
    /* App id beside the display name: present only when a display name is
       declared, weak enough to stay secondary, single-line with ellipsis. */
    .app-link .id {
      flex: 0 1 auto;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-size: var(--ak-fs-xs, 12px);
      font-weight: 500;
      color: var(--ak-text-dim);
    }
    .app-link .count {
      flex: 0 0 auto;
      margin-left: auto;
      font-size: var(--ak-fs-xs, 12px);
      font-weight: 500;
      color: var(--ak-text-dim);
      font-variant-numeric: tabular-nums;
    }
    .progs {
      margin: var(--ak-space-1) 0 0 var(--ak-space-3);
      padding-left: var(--ak-space-2);
      border-left: 1px solid var(--ak-border);
      display: flex;
      flex-direction: column;
    }
    a.prog {
      display: flex;
      align-items: center;
      gap: var(--ak-space-2);
      /* Compact 28px rows, one line each (webui-ui: 侧栏折叠与紧凑行). */
      min-height: var(--ak-row-h, 28px);
      padding: 0 var(--ak-space-2);
      border-radius: var(--ak-radius-sm, 6px);
      text-decoration: none;
      /* Neutral: status colour lives on the dot, never on the name. */
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-md, 14px);
      font-variant-numeric: tabular-nums;
      box-sizing: border-box;
    }
    a.prog:hover {
      background: var(--ak-surface-2);
      color: var(--ak-text);
    }
    a.prog[data-active='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover);
    }
    /* 6px leading status dot — the only place a status hue appears here.
       Each state also differs by position and the accessible name. */
    a.prog .dot {
      flex: 0 0 6px;
      width: 6px;
      height: 6px;
      border-radius: 50%;
      background: var(--ak-status-dormant, #94a0b4);
    }
    a.prog[data-state='running'] .dot {
      background: var(--ak-status-done, #46d189);
    }
    a.prog[data-state='starting'] .dot,
    a.prog[data-state='stopping'] .dot {
      background: var(--ak-status-starting, #6ea8fe);
    }
    a.prog[data-state='backoff'] .dot {
      background: var(--ak-status-working, #f2b04e);
    }
    a.prog[data-state='fatal'] .dot {
      background: var(--ak-status-failed, #f47174);
    }
    a.prog .name {
      flex: 1 1 auto;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .empty {
      padding: var(--ak-space-3);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm, 13px);
    }
    /* The empty state names the current registration commands — a path is
       shown in the mono face, like the dashboard's empty hint (design D6). */
    .empty code {
      font-family: var(--ak-font-mono, monospace);
      color: var(--ak-text);
    }
    /* Standalone records: a small section label, then top-level program rows
       (same node style as an app's programs, without the app indent). */
    .standalone {
      margin: 0 0 var(--ak-space-2);
    }
    .section-label {
      padding: var(--ak-space-1) var(--ak-space-3);
      font-size: var(--ak-fs-sm, 13px);
      font-weight: 600;
      color: var(--ak-text-dim);
    }
    .progs.standalone-list {
      margin-left: 0;
      padding-left: 0;
      border-left: none;
    }
  `

  private go(e: MouseEvent, path: string): void {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return
    e.preventDefault()
    navigate(path)
  }

  /** One program node; `app === null` marks a standalone (top-level) record. */
  private renderProgram(p: ProgramInfo, app: string | null) {
    const href =
      app === null
        ? `/program/${encodeURIComponent(p.name)}`
        : `/app/${encodeURIComponent(app)}/program/${encodeURIComponent(p.name)}`
    const active =
      app === null
        ? p.name === this.selectedProgram && this.selectedApp === ''
        : p.name === this.selectedProgram && app === this.selectedApp
    const desc = p.program_desc ?? p.description
    const hint = desc ? `${p.name} — ${stateLabel(p.state)} — ${desc}` : `${p.name} — ${stateLabel(p.state)}`
    return html`
      <a
        class="prog"
        data-state=${p.state}
        data-app=${app ?? ''}
        data-program=${p.name}
        data-standalone=${app === null ? 'true' : nothing}
        data-active=${active}
        href=${href}
        @click=${(e: MouseEvent) => this.go(e, href)}
        title=${hint}
        aria-label=${hint}
      >
        <span class="dot" aria-hidden="true"></span>
        <span class="name">${p.name}</span>
      </a>
    `
  }

  /** A tree app's own description (the owning record's `desc`), if any row
      carries one; shown as the hover/accessible hint. */
  private appDesc(app: TreeApp): string | null {
    return app.programs.find((p) => p.description)?.description ?? null
  }

  private renderApp(app: TreeApp) {
    const desc = this.appDesc(app)
    const title = desc ? `${app.name} — ${desc}` : app.name
    return html`
      <section class="app" data-app=${app.name}>
        <a
          class="app-link"
          href=${`/app/${encodeURIComponent(app.name)}`}
          data-active=${app.name === this.selectedApp}
          aria-label=${`${title}，${app.programs.length} 个程序`}
          title=${title}
          @click=${(e: MouseEvent) => this.go(e, `/app/${encodeURIComponent(app.name)}`)}
        >
          <span class="mark" aria-hidden="true">${icon('app', 14)}</span>
          <span class="name">${app.name}</span>
          <span class="count">${app.programs.length}</span>
        </a>
        ${app.programs.length > 0
          ? html`<div class="progs" role="group" aria-label=${`${app.name} 的程序`}>
              ${app.programs.map((p) => this.renderProgram(p, app.name))}
            </div>`
          : nothing}
      </section>
    `
  }

  render() {
    if (this.apps.length === 0 && this.standalonePrograms.length === 0) {
      return html`<div class="empty">
        没有已注册的应用或散装程序（<code>ak compose &lt;目录&gt;</code> /
        <code>ak run -- &lt;命令&gt;</code> 注册后出现在这里）
      </div>`
    }
    return html`
      ${this.apps.map((app) => this.renderApp(app))}
      ${this.standalonePrograms.length > 0
        ? html`<section class="standalone" aria-label="散装程序">
            <div class="section-label">散装程序</div>
            <div class="progs standalone-list" role="group" aria-label="散装程序">
              ${this.standalonePrograms.map((p) => this.renderProgram(p, null))}
            </div>
          </section>`
        : nothing}
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-console-tree': AkConsoleTree
  }
}
