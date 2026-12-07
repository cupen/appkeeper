/**
 * Dashboard (route `/`): one global program table. Every registered app
 * contributes a group whose title row carries the app name and program
 * count; apps that contain a fatal or backing-off program are listed first,
 * and inside a group those rows lead, so "who is down" is visible without
 * drilling in (webui-ui: 全局程序总览). Standalone programs form their own
 * last group (「散装程序」). The sidebar already is the app directory — this
 * view intentionally has no app cards.
 *
 * Daemon system metrics live in the overview bar; the degraded-transport
 * banners stay here because they qualify the data this table shows.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { ConsoleController, consoleStore, type ConsoleStore } from '../lib/store.js'
import { isStandalone, type ProgramInfo } from '../lib/types.js'
import { navigate } from '../router.js'
import { viewStyles } from '../styles/shared.js'
import '../components/program-table.js'
import type { ProgramGroup, ProgramSelectDetail } from '../components/program-table.js'

/** Fatal first, then backing off, then everything else. */
const STATE_RANK: Record<string, number> = { fatal: 0, backoff: 1 }

function rank(state: string): number {
  return STATE_RANK[state] ?? 2
}

interface AppGroup {
  app: string
  programs: ProgramInfo[]
  worst: number
}

/** The group's app-level description (any row's `description`), if declared. */
function groupDescription(group: AppGroup): string | null {
  return group.programs.find((p) => p.description)?.description ?? null
}

/** Within-group order: problem rows first, then by name (spec: 故障程序无需下钻可见). */
function sortRows(programs: ProgramInfo[]): ProgramInfo[] {
  return [...programs].sort(
    (a, b) => rank(a.state) - rank(b.state) || a.name.localeCompare(b.name),
  )
}

@customElement('ak-dashboard')
export class AkDashboard extends LitElement {
  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  private console: ConsoleController | null = null

  static styles = [
    viewStyles,
    css`
      :host {
        flex: 1;
        min-height: 0;
        overflow-y: auto;
        display: flex;
        flex-direction: column;
        gap: var(--ak-space-4);
        /* Horizontal padding belongs to ak-app main alone (shell alignment). */
        padding: var(--ak-space-4) 0;
        box-sizing: border-box;
      }
      .page-head {
        margin-bottom: 0;
      }
      /* Transport banners: tone in the border, explanatory text on the
         regular token so it clears 4.5:1 in both themes
         (webui-visual-system: 文字对比度与标签语言). */
      .banner {
        padding: var(--ak-space-2) var(--ak-space-3);
        border-radius: var(--ak-radius-sm);
        font-size: var(--ak-fs-sm);
        background: var(--ak-surface);
        color: var(--ak-text);
        border: 1px solid var(--ak-border);
      }
      .banner[data-mode='poll'] {
        border-color: var(--ak-status-working-border, var(--ak-border));
      }
      .banner[data-mode='offline'] {
        border-color: var(--ak-status-failed-border);
      }
      ak-program-table {
        display: block;
        min-width: 0;
      }
    `,
  ]

  connectedCallback(): void {
    super.connectedCallback()
    this.console = new ConsoleController(this, this.store)
  }

  private get consoleState() {
    return this.console?.snapshot ?? { doc: null, transport: 'connecting' as const }
  }

  /**
   * Group by app; apps holding a problem program come first, then by name.
   * Within a group the problem rows lead (spec: 故障程序无需下钻可见). The
   * standalone section is appended last, never as an app group (no forged
   * app name) and never mixed into one.
   */
  private groups(): ProgramGroup[] {
    const map = new Map<string, ProgramInfo[]>()
    const standalone: ProgramInfo[] = []
    for (const p of this.consoleState.doc?.programs ?? []) {
      if (isStandalone(p)) {
        standalone.push(p)
        continue
      }
      const list = map.get(p.app) ?? []
      list.push(p)
      map.set(p.app, list)
    }
    const appGroups: AppGroup[] = [...map].map(([app, programs]) => ({
      app,
      programs: sortRows(programs),
      worst: Math.min(...programs.map((p) => rank(p.state))),
    }))
    appGroups.sort((a, b) => a.worst - b.worst || a.app.localeCompare(b.app))
    const groups: ProgramGroup[] = appGroups.map((g) => ({
      app: g.app,
      desc: groupDescription(g),
      programs: g.programs,
    }))
    if (standalone.length > 0) {
      groups.push({ app: '', desc: null, programs: sortRows(standalone) })
    }
    return groups
  }

  private get appCount(): number {
    return new Set(
      (this.consoleState.doc?.programs ?? []).filter((p) => !isStandalone(p)).map((p) => p.app),
    ).size
  }

  /**
   * Pending entries for every row in the single table: match on the program
   * name, since a standalone pending entry has no owning app to scope by.
   */
  private pendingOf(): string[] {
    const names = new Set((this.consoleState.doc?.programs ?? []).map((p) => p.name))
    return (this.consoleState.doc?.pending.programs ?? [])
      .filter((x) => names.has(x.program))
      .map((x) => x.program)
  }

  private onSelect(e: Event): void {
    const detail = (e as CustomEvent<ProgramSelectDetail>).detail
    if (!detail?.program) return
    // A standalone row has no app: it lands on the app-less detail route.
    if (!detail.app) {
      navigate(`/program/${encodeURIComponent(detail.program)}`)
      return
    }
    navigate(`/app/${encodeURIComponent(detail.app)}/program/${encodeURIComponent(detail.program)}`)
  }

  render() {
    const { doc, transport } = this.consoleState
    const groups = this.groups()
    const total = doc?.programs.length ?? 0
    return html`
      <header class="page-head">
        <div>
          <h1 class="page-title">总览</h1>
          <p class="page-sub">${this.appCount} 个应用 · ${total} 个程序</p>
        </div>
      </header>
      ${transport === 'poll'
        ? html`<div class="banner" data-mode="poll" role="status">
            实时连接已断开 — 正以轮询方式刷新（数据可能略有延迟）
          </div>`
        : nothing}
      ${transport === 'offline'
        ? html`<div class="banner" data-mode="offline" role="alert">
            后端不可达 — 显示的是最后已知数据（已过期）；恢复后将自动更新
          </div>`
        : nothing}
      ${doc && total === 0
        ? html`<div class="panel">
            <div class="empty">
              <span class="title">还没有应用</span>
              <p class="hint">
                <code class="mono">ak compose &lt;目录&gt;</code>
                注册后，这里的程序总表会按应用分组列出全部程序。
              </p>
            </div>
          </div>`
        : html`<ak-program-table
            .groups=${groups}
            .pending=${this.pendingOf()}
            .store=${this.store}
            caption=${`${total} 个程序`}
            @program-select=${this.onSelect}
          ></ak-program-table>`}
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-dashboard': AkDashboard
  }
}
