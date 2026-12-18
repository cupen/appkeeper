/**
 * Dashboard (route `/`): the health summary bar on top, then one
 * `ak-app-card` per app (webui-ui: 全局程序总览 — design D7/D8).
 *
 * Cards answer "who is down" without drilling in: they are ordered by the
 * most severe state inside them and then by app name, and the rows inside a
 * card lead with the fatal / backing-off programs. Standalone programs get
 * their own last card titled 「散装程序」 — never a forged app name.
 *
 * Every card is the same component with the same shared column grid, and the
 * one rate-window switch is page-level (beside the title), so it covers every
 * card at once. Daemon system metrics live in the overview bar; the
 * degraded-transport banners are rendered by the shell so every route shares
 * one prompt.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property } from 'lit/decorators.js'
import { ConsoleController, consoleStore, type ConsoleStore } from '../lib/store.js'
import { isStandalone, type ProgramInfo } from '../lib/types.js'
import { navigate } from '../router.js'
import { viewStyles } from '../styles/shared.js'
import '../components/app-card.js'
import '../components/health-summary.js'
import '../components/program-table.js'
import '../components/rate-window.js'
import type { ProgramSelectDetail } from '../components/program-table.js'

/** Fatal first, then backing off, then everything else. */
const STATE_RANK: Record<string, number> = { fatal: 0, backoff: 1 }

function rank(state: string): number {
  return STATE_RANK[state] ?? 2
}

/** One card's data: identity, optional desc, rows in display order. */
interface AppCardModel {
  app: string
  desc: string | null
  programs: ProgramInfo[]
  worst: number
}

/** The card's app-level description (any row's `description`), if declared. */
function cardDescription(card: AppCardModel): string | null {
  return card.programs.find((p) => p.description)?.description ?? null
}

/** Within-card order: problem rows first, then by name (spec: 故障程序无需下钻可见). */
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
      /* The one page-level rate switch: every card follows it
         (webui-ui: 单一速率窗口控件). */
      .head-actions {
        display: flex;
        align-items: center;
        gap: var(--ak-space-2);
        flex-wrap: wrap;
      }
      /* Cards stack in one column and share the content column's edges
         (webui-visual-system: 卡片单列 / 卡片与内容列对齐). */
      .cards {
        display: flex;
        flex-direction: column;
        gap: var(--ak-space-4);
        min-width: 0;
      }
      ak-app-card,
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
    return (
      this.console?.snapshot ?? {
        doc: null,
        transport: 'connecting' as const,
        mode: 'daemon' as const,
      }
    )
  }

  /** `ak dev` host: pending/apply entries do not exist (add-dev-webui 7.2). */
  private get devMode(): boolean {
    return this.consoleState.mode === 'dev'
  }

  /**
   * One card per app, apps holding a problem program first, then by app name.
   * Within a card the problem rows lead (spec: 故障程序无需下钻可见). The
   * standalone card is appended last, never mixed into an app card and never
   * given a forged app name.
   */
  private cards(): AppCardModel[] {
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
    const appCards: AppCardModel[] = [...map].map(([app, programs]) => ({
      app,
      desc: null,
      programs: sortRows(programs),
      worst: Math.min(...programs.map((p) => rank(p.state))),
    }))
    appCards.sort((a, b) => a.worst - b.worst || a.app.localeCompare(b.app))
    const cards: AppCardModel[] = appCards.map((c) => ({
      ...c,
      desc: cardDescription(c),
    }))
    if (standalone.length > 0) {
      cards.push({ app: '', desc: null, programs: sortRows(standalone), worst: 2 })
    }
    return cards
  }

  private get appCount(): number {
    return new Set(
      (this.consoleState.doc?.programs ?? []).filter((p) => !isStandalone(p)).map((p) => p.app),
    ).size
  }

  /**
   * Pending entries for every row: match on the program name, since a
   * standalone pending entry has no owning app to scope by.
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

  private renderCard(card: AppCardModel, pending: string[]) {
    const app = card.app
    return html`<ak-app-card
      app=${app}
      heading=${app || '散装程序'}
      desc=${card.desc ?? ''}
      .programs=${card.programs}
    >
      <ak-program-table
        card
        .programs=${card.programs}
        .pending=${pending}
        .metrics=${this.store.metrics}
        .store=${this.store}
        emptyText=${app ? '该应用没有声明任何程序' : '暂无散装程序'}
        @program-select=${this.onSelect}
      ></ak-program-table>
    </ak-app-card>`
  }

  render() {
    const { doc } = this.consoleState
    const cards = this.cards()
    const total = doc?.programs.length ?? 0
    const pending = this.devMode ? [] : this.pendingOf()
    return html`
      <header class="page-head">
        <div>
          <h1 class="page-title">总览</h1>
          <p class="page-sub">${this.appCount} 个应用 · ${total} 个程序</p>
        </div>
        ${doc && total > 0
          ? html`<div class="head-actions"><ak-rate-window></ak-rate-window></div>`
          : nothing}
      </header>
      ${doc
        ? html`<ak-health-summary
            .doc=${doc}
            .system=${this.store.metrics?.system ?? null}
          ></ak-health-summary>`
        : nothing}
      ${doc && total === 0
        ? html`<div class="panel">
            <div class="empty">
              <span class="title">还没有应用</span>
              <p class="hint">
                <code class="mono">ak compose &lt;目录&gt;</code>
                注册后，这里会按应用列出程序卡片。
              </p>
            </div>
          </div>`
        : html`<div class="cards">
            ${cards.map((card) => this.renderCard(card, pending))}
          </div>`}
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-dashboard': AkDashboard
  }
}
