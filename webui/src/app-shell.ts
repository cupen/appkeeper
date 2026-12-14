/**
 * App shell: brand sidebar + routed outlet — the minimal frame that
 * survives the sebas-webui template cleanup. All session-workbench views
 * (project rail, sessions, transcript, composer, settings modal) were
 * deleted with the domain they served; the console surface itself is
 * specified by the `webui-ui` capability and lands in follow-up changes.
 *
 * Link interception is document-level (composedPath) so anchors rendered
 * inside any view's shadow root navigate SPA-side too — shadow retargeting
 * hides them from a shell-scoped listener.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, state } from 'lit/decorators.js'
import { matchRoute, navigate, type RouteDef } from './router.js'
import { ConsoleController, consoleStore } from './lib/store.js'
import { isStandalone, type ProgramInfo } from './lib/types.js'
import { getThemeMode, setThemeMode, type ThemeMode } from './theme.js'
import { loadSidebarCollapsed, saveSidebarCollapsed } from './lib/prefs.js'
import { scrollbarStyles } from './styles/shared.js'
import { icon } from './components/icons.js'

// Views (side-effect imports register the custom elements).
import './views/dashboard.js'
import './views/app-overview.js'
import './views/program-detail.js'
import './components/console-tree.js'
import './components/overview-bar.js'
import './components/credential-gate.js'
import './components/version-dialog.js'
import './components/action-results.js'

// Exported for tests: the route resolution audit iterates these. Deep links
// to unknown paths fall through to the dashboard like any unmatched path.
export const ROUTES: RouteDef[] = [
  { id: 'dashboard', pattern: '/' },
  { id: 'app', pattern: '/app/:app' },
  { id: 'program', pattern: '/app/:app/program/:program' },
  // A standalone record (ak run product) has no app parent, so its detail
  // page is addressed by program name alone (add-standalone-programs D7).
  { id: 'standalone', pattern: '/program/:program' },
]

/** Theme-mode labels: the brand slot's three-way switch (design D4). */
const THEME_LABELS: Record<ThemeMode, string> = {
  system: '跟随系统',
  dark: '暗',
  light: '亮',
}
const THEME_MODES: ThemeMode[] = ['system', 'dark', 'light']

@customElement('ak-app')
export class AkApp extends LitElement {
  private console = new ConsoleController(this, consoleStore)

  @state() private routeId: string = 'dashboard'
  /** About dialog visibility (show-build-version D3/D4). */
  @state() private versionDialogOpen = false
  /** Narrow-screen drawer state: collapsed by default (design D3). */
  @state() private navOpen = false
  /** Current theme mode, mirrored into the brand slot's switch (design D4). */
  @state() private themeMode: ThemeMode = getThemeMode()
  /**
   * Wide-screen sidebar collapse (webui-ui: 侧栏折叠与紧凑行 / design D12),
   * persisted so reopening the page keeps the choice.
   */
  @state() private navCollapsed: boolean = loadSidebarCollapsed()

  private params: Record<string, string> = {}
  /** Set while a removal-driven redirect is queued (one shot). */
  private redirecting = false
  private onNavigateBound: () => void = () => {}
  private onClick: (e: MouseEvent) => void = () => {}
  /** Esc closes the narrow-screen drawer and returns focus to its toggle. */
  private onKeydown: (e: KeyboardEvent) => void = (e: KeyboardEvent) => {
    if (e.key !== 'Escape' || !this.navOpen) return
    this.closeNav()
  }

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      /* 应用框架：100vh 固定高度 + overflow hidden，侧栏与出口区各自
         内部滚动，页面本身不滚。环境渐变背景沿用模板骨架。 */
      display: flex;
      width: 100vw;
      height: 100vh;
      min-height: 0;
      overflow: hidden;
      background: var(--ak-bg);
      background-image: radial-gradient(1100px 480px at 82% -12%, rgba(91, 100, 242, 0.09), transparent 62%),
        radial-gradient(900px 420px at -8% 108%, rgba(56, 209, 221, 0.05), transparent 60%);
      background-attachment: fixed;
      color: var(--ak-text);
    }
    nav {
      width: 220px;
      flex: 0 0 auto;
      position: sticky;
      top: 0;
      height: 100vh;
      box-sizing: border-box; /* 高度吃进 padding，否则 100vh+padding 撑破框架 */
      min-height: 0; /* flex 项默认 min-height:auto 会撑破 100vh 框架 */
      overflow-y: auto;
      background: var(--ak-surface);
      border-right: 1px solid var(--ak-border);
      padding: var(--ak-space-4) var(--ak-space-3);
      display: flex;
      flex-direction: column;
    }
    ak-console-tree {
      margin-top: var(--ak-space-3);
      flex: 1;
      min-height: 0;
    }
    /* Wide-screen collapse entry (webui-ui: 侧栏折叠与紧凑行): one 28px
       icon button on the rail's brand row; hidden on narrow screens, where
       the top bar's own toggle owns navigation. */
    .nav-collapse {
      align-self: flex-end;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      width: var(--ak-row-h, 28px);
      height: var(--ak-row-h, 28px);
      padding: 0;
      border: 1px solid transparent;
      border-radius: var(--ak-radius-sm);
      background: none;
      color: var(--ak-text-dim);
      cursor: pointer;
      box-sizing: border-box;
    }
    .nav-collapse:hover {
      background: var(--ak-surface-2);
      color: var(--ak-text-bright);
    }
    .nav-collapse:focus-visible {
      outline: var(--ak-focus-ring);
      outline-offset: 2px;
    }
    /* Collapsed rail: brand mark plus one shortcut per app/program, so the
       current selection stays identifiable without the tree
       (webui-ui: 折叠不丢选中项). */
    .rail {
      display: none;
      margin-top: var(--ak-space-3);
      flex-direction: column;
      gap: 2px;
      width: 100%;
    }
    .rail-node {
      display: grid;
      place-items: center;
      height: var(--ak-row-h, 28px);
      border-radius: var(--ak-radius-sm);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-xs, 12px);
      font-weight: 600;
      text-decoration: none;
      overflow: hidden;
      white-space: nowrap;
    }
    .rail-node:hover {
      background: var(--ak-surface-2);
      color: var(--ak-text);
    }
    .rail-node[data-active='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover);
    }
    @media (min-width: 721px) {
      nav[data-collapsed='true'] {
        width: 56px;
        padding-inline: var(--ak-space-1);
      }
      nav[data-collapsed='true'] .brand .name,
      nav[data-collapsed='true'] .brand .mode-badge,
      nav[data-collapsed='true'] .version,
      nav[data-collapsed='true'] .theme-switch,
      nav[data-collapsed='true'] ak-console-tree,
      nav[data-collapsed='true'] .nav-toggle {
        display: none;
      }
      nav[data-collapsed='true'] .brand-block {
        align-items: center;
      }
      nav[data-collapsed='true'] .brand {
        padding: var(--ak-space-2) 0;
      }
      nav[data-collapsed='true'] .nav-collapse {
        align-self: center;
      }
      nav[data-collapsed='true'] .rail {
        display: flex;
      }
    }
    .brand-block {
      display: flex;
      flex-direction: column;
      align-items: flex-start;
      min-width: 0;
    }
    .brand {
      display: flex;
      align-items: center;
      gap: var(--ak-space-3);
      padding: var(--ak-space-2);
      text-decoration: none;
      color: var(--ak-text-bright);
    }
    .brand .mark {
      display: grid;
      place-items: center;
      width: 28px;
      height: 28px;
      flex: 0 0 auto;
      border-radius: var(--ak-radius-md);
      background: linear-gradient(135deg, var(--ak-accent-strong), #4338ca);
      color: var(--ak-accent-ink);
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-md, 14px);
      font-weight: 700;
      box-shadow:
        var(--ak-shadow-1),
        inset 0 1px 0 rgba(255, 255, 255, 0.18);
    }
    .brand .name {
      font-weight: 700;
      font-size: var(--ak-fs-lg, 16px);
      letter-spacing: 0.01em;
    }
    /* Visible host marker: only the ak dev console shows it, so an operator
       never mistakes the in-process console for the daemon one
       (webui-ui: dev 模式标注). Neutral tokens; text uses the bright step. */
    .mode-badge {
      display: inline-flex;
      align-items: center;
      height: 18px;
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      border: 1px solid var(--ak-border-strong);
      border-radius: var(--ak-radius-full);
      background: var(--ak-surface-3);
      color: var(--ak-text-bright);
      font-family: var(--ak-font-mono);
      font-size: var(--ak-fs-xs, 12px);
      font-weight: 700;
      letter-spacing: 0.08em;
    }
    /* Version slot under the app name (show-build-version D3): same small
       grey type as the old brand caption, aligned with the name text, and it
       never adds height to the brand row itself. */
    .version {
      margin-left: calc(var(--ak-space-2) + 28px + var(--ak-space-3));
      padding: 0;
      border: none;
      background: none;
      font: inherit;
      font-size: var(--ak-fs-xs, 12px);
      color: var(--ak-text-dim);
      cursor: pointer;
      border-radius: var(--ak-radius-sm);
      /* Discoverability (design D4): it is a double-click target, so the
         pointer cursor and a hover/focus underline say so — hover/focus
         brighten, never dim. */
    }
    .version:hover,
    .version:focus-visible {
      color: var(--ak-text);
      text-decoration: underline;
      text-underline-offset: 3px;
    }
    .version:focus-visible {
      outline: var(--ak-focus-ring, 1px solid #7c86ff);
      outline-offset: 2px;
    }
    /* Three-way theme switch in the brand slot; visible on narrow, unlike version. */
    .theme-switch {
      display: inline-flex;
      gap: 2px;
      margin-left: calc(var(--ak-space-2) + 28px + var(--ak-space-3));
      padding: 2px;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-full);
      background: var(--ak-surface-2);
      box-sizing: border-box;
    }
    .theme-btn {
      appearance: none;
      border: none;
      background: none;
      color: var(--ak-text-dim);
      font: inherit;
      font-size: var(--ak-fs-xs, 12px);
      line-height: 1;
      padding: 0 var(--ak-space-2);
      min-height: calc(var(--ak-control-h, 32px) - 8px);
      border-radius: var(--ak-radius-full);
      cursor: pointer;
    }
    .theme-btn:hover {
      color: var(--ak-text);
    }
    .theme-btn[aria-pressed='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover);
    }
    .theme-btn:focus-visible {
      outline: var(--ak-focus-ring, 1px solid #7c86ff);
      outline-offset: 2px;
    }
    /* Narrow-screen top bar: the toggle replaces the always-on tree. */
    .nav-toggle {
      display: none;
    }
    .nav-scrim {
      display: none;
    }
    main {
      flex: 1;
      min-width: 0;
      min-height: 0;
      display: flex;
      flex-direction: column;
      /* The one and only horizontal page padding: the overview bar and every
         routed view carry zero horizontal padding of their own, so their left
         and right edges cannot drift apart (webui-visual-system: 单一内容列). */
      padding: var(--ak-space-3) var(--ak-gutter);
      gap: var(--ak-space-3);
      box-sizing: border-box;
    }
    ak-overview-bar {
      flex: 0 0 auto;
    }
    /* Degraded-transport banners (webui-ui: 状态实时刷新 / 后端不可达降级).
       Shell-level so every route shares the same single prompt; tone lives in
       the border, explanatory text on the regular token for 4.5:1. */
    .banner {
      flex: 0 0 auto;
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
    .outlet {
      flex: 1;
      min-height: 0;
      min-width: 0;
      display: flex;
      flex-direction: column;
      position: relative;
    }
    /* Route change mounts a fresh view — replay a soft rise-in. */
    .outlet > * {
      animation: appkeeper-view-in 0.28s var(--ak-ease) both;
      min-height: 0;
    }
    @keyframes appkeeper-view-in {
      from {
        opacity: 0;
        transform: translateY(6px);
      }
      to {
        opacity: 1;
        transform: none;
      }
    }
    @media (prefers-reduced-motion: reduce) {
      .outlet > * {
        animation: none;
      }
    }
    @media (max-width: 720px) {
      :host {
        flex-direction: column;
      }
      /* Nav is the top bar; the tree returns as an overlay drawer (design D3). */
      nav {
        position: relative;
        z-index: 20;
        height: auto;
        width: auto;
        overflow: visible;
        border-right: none;
        border-bottom: 1px solid var(--ak-border);
        padding: var(--ak-space-2) var(--ak-space-4) var(--ak-space-3);
      }
      main {
        /* Still the only horizontal padding, just tighter on narrow screens. */
        padding: var(--ak-space-3) var(--ak-space-4);
      }
      .version {
        display: none;
      }
      /* The wide-screen collapse entry does not exist on narrow screens. */
      .nav-collapse {
        display: none;
      }
      /* Brand row keeps the theme switch beside it (4.3: never hidden). */
      .brand-block {
        flex-direction: row;
        align-items: center;
        gap: var(--ak-space-2);
        flex-wrap: wrap;
        position: relative;
        z-index: 22;
      }
      .theme-switch {
        margin-left: auto;
      }
      .nav-toggle {
        display: flex;
        position: relative;
        z-index: 22;
        align-items: center;
        gap: var(--ak-space-2);
        width: 100%;
        margin-top: var(--ak-space-2);
        min-height: var(--ak-control-h, 32px);
        padding: 0 var(--ak-space-2);
        border: 1px solid var(--ak-border);
        border-radius: var(--ak-radius-md);
        background: var(--ak-surface-2);
        color: var(--ak-text);
        font: inherit;
        font-size: var(--ak-fs-md, 14px);
        text-align: left;
        cursor: pointer;
        box-sizing: border-box;
      }
      .nav-toggle .chevron {
        flex: 0 0 auto;
        color: var(--ak-text-dim);
      }
      .nav-current {
        flex: 1 1 auto;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--ak-text-dim);
      }
      /* Collapsed: the tree leaves the flow; open: an overlay drawer below the bar. */
      .tree {
        display: none;
        margin-top: 0;
      }
      nav[data-nav-open='true'] .tree {
        display: block;
        position: absolute;
        top: 100%;
        left: 0;
        right: 0;
        z-index: 21;
        max-height: 70vh;
        overflow-y: auto;
        padding: var(--ak-space-3) var(--ak-space-3) var(--ak-space-4);
        background: var(--ak-surface);
        border-bottom: 1px solid var(--ak-border);
        box-shadow: var(--ak-shadow-2);
        box-sizing: border-box;
      }
      nav[data-nav-open='true'] .nav-scrim {
        display: block;
        position: fixed;
        inset: 0;
        z-index: 19;
        background: rgba(0, 0, 0, 0.42);
      }
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.onNavigateBound = this.onNavigate.bind(this)
    this.onClick = (e: MouseEvent) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey)
        return
      for (const node of e.composedPath()) {
        if (!(node instanceof HTMLAnchorElement)) continue
        const href = node.getAttribute('href')
        if (href && href.startsWith('/')) {
          e.preventDefault()
          navigate(href)
        }
        break
      }
    }
    window.addEventListener('popstate', this.onNavigateBound)
    document.addEventListener('click', this.onClick)
    document.addEventListener('keydown', this.onKeydown)
    this.onNavigate()
  }

  disconnectedCallback(): void {
    window.removeEventListener('popstate', this.onNavigateBound)
    document.removeEventListener('click', this.onClick)
    document.removeEventListener('keydown', this.onKeydown)
    super.disconnectedCallback()
  }

  private onNavigate(): void {
    const match = matchRoute(ROUTES, location.pathname)
    if (!match) {
      // Unknown path: render the dashboard rather than a dead screen.
      this.routeId = 'dashboard'
      this.params = {}
    } else {
      this.routeId = match.id
      this.params = match.params
    }
    // `params` is not reactive and `routeId` may be unchanged (app → another
    // app): a same-route navigation must still re-render the outlet.
    this.redirecting = false
    this.requestUpdate()
  }

  /**
   * guard-remove-until-stopped 4.3: navigation fallback after a removal. If
   * the app (or program) behind the current URL vanished from the projection —
   * the remove landed through another client (CLI, another tab) — move to a
   * still-resolving view instead of leaving a dead page with stale controls.
   * Only an established projection is authoritative: a null/empty doc (initial
   * load, daemon offline) must not trigger a redirect.
   */
  protected updated(): void {
    if (this.redirecting) return
    const doc = this.console.snapshot.doc
    if (!doc) return
    if (this.routeId === 'standalone') {
      // A standalone program is addressed by name alone. Once an established
      // projection no longer carries the record (removed by another client),
      // leave the dead page for the dashboard.
      const name = decodeURIComponent(this.params['program'] ?? '')
      if (doc.programs.some((p) => isStandalone(p) && p.name === name)) return
      this.redirecting = true
      queueMicrotask(() => navigate('/'))
      return
    }
    if (this.routeId !== 'app' && this.routeId !== 'program') return
    const app = decodeURIComponent(this.params['app'] ?? '')
    const programs = this.programsOf(app)
    const apps = new Set(doc.programs.filter((p) => !isStandalone(p)).map((p) => p.app))
    // Leave when the app record was removed or the projection knows it is
    // gone. An app with no programs but a live record keeps its overview
    // (which renders its own empty state); an unestablished projection must
    // never redirect.
    const gone = consoleStore.wasAppRemoved(app) || (apps.size > 0 && !apps.has(app))
    if (programs.length > 0 || !gone) return
    // Defer: navigating from inside `updated` would schedule another update
    // in the same cycle (and `navigate` dispatches popstate synchronously).
    const next = [...apps].sort()[0]
    this.redirecting = true
    queueMicrotask(() => navigate(next ? `/app/${encodeURIComponent(next)}` : '/'))
  }

  private programsOf(app: string): ProgramInfo[] {
    return this.console.snapshot.doc?.programs.filter((p) => p.app === app) ?? []
  }

  /** True only for the `ak dev` host; a failed probe reads as `daemon`. */
  private get devMode(): boolean {
    return this.console.snapshot.mode === 'dev'
  }

  /** Human label for the collapsed top bar: the currently selected node. */
  private currentNavLabel(): string {
    const app = decodeURIComponent(this.params['app'] ?? '')
    const program = decodeURIComponent(this.params['program'] ?? '')
    if (this.routeId === 'program') return app ? `${app} / ${program}` : program
    if (this.routeId === 'app') return app
    if (this.routeId === 'standalone') return program
    return '总览'
  }

  private toggleNav(): void {
    this.navOpen = !this.navOpen
  }

  /** Wide-screen collapse; the choice survives a reload (design D12). */
  private toggleCollapsed(): void {
    this.navCollapsed = !this.navCollapsed
    saveSidebarCollapsed(this.navCollapsed)
  }

  /** Close the narrow-screen drawer; return focus to the control that opened it. */
  private closeNav(): void {
    if (!this.navOpen) return
    this.navOpen = false
    this.renderRoot.querySelector<HTMLButtonElement>('.nav-toggle')?.focus()
  }

  /** A native button already fires `click` on Enter/Space; prevent the double. */
  private onNavToggleKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Enter' && e.key !== ' ') return
    e.preventDefault()
    this.toggleNav()
  }

  private selectTheme(mode: ThemeMode): void {
    setThemeMode(mode)
    this.themeMode = getThemeMode()
  }

  /** Version slot label: the projected daemon version, `v—` before any projection. */
  private versionLabel(): string {
    const version = this.console.snapshot.doc?.daemon.version
    return version ? `v${version}` : 'v—'
  }

  private openVersionDialog(): void {
    this.versionDialogOpen = true
  }

  /**
   * Keyboard equivalent of the double-click (webui-ui: 键盘与关闭). Enter/Space
   * would otherwise also fire a synthesised `click`; preventing the default
   * keeps the dialog from being toggled by one keypress.
   */
  private onVersionKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Enter' && e.key !== ' ') return
    e.preventDefault()
    this.openVersionDialog()
  }

  private async closeVersionDialog(): Promise<void> {
    this.versionDialogOpen = false
    await this.updateComplete
    // The trigger is outside the dialog, so focusing it never re-opens.
    this.renderRoot.querySelector<HTMLButtonElement>('.version')?.focus()
  }

  protected render(): unknown {
    const { doc, transport } = this.console.snapshot
    const all = doc?.programs ?? []
    // Standalone records belong to no app: they never create an app node (and
    // must never forge one) — the sidebar lists them as top-level programs.
    const apps = [...new Set(all.filter((p) => !isStandalone(p)).map((p) => p.app))].map(
      (name) => ({ name, programs: this.programsOf(name) }),
    )
    const standalonePrograms = all
      .filter((p) => isStandalone(p))
      .sort((a, b) => a.name.localeCompare(b.name))
    const selectedApp =
      this.routeId === 'app' || this.routeId === 'program'
        ? decodeURIComponent(this.params['app'] ?? '')
        : ''
    const selectedProgram =
      this.routeId === 'program' || this.routeId === 'standalone'
        ? decodeURIComponent(this.params['program'] ?? '')
        : ''
    return html`
      <nav
        aria-label="Primary"
        data-nav-open=${this.navOpen ? 'true' : 'false'}
        data-collapsed=${this.navCollapsed ? 'true' : 'false'}
      >
        <button
          class="nav-collapse"
          type="button"
          aria-pressed=${String(this.navCollapsed)}
          aria-label=${this.navCollapsed ? '展开侧栏' : '折叠侧栏'}
          title=${this.navCollapsed ? '展开侧栏' : '折叠侧栏'}
          @click=${() => this.toggleCollapsed()}
        >
          ${icon(this.navCollapsed ? 'chevrons-right' : 'chevrons-left')}
        </button>
        <div class="brand-block">
          <a class="brand" href="/">
            <span class="mark" aria-hidden="true">ak</span>
            <span class="name">appkeeper</span>
            ${this.devMode
              ? html`<span class="mode-badge" role="status" aria-label="开发模式">DEV</span>`
              : nothing}
          </a>
          <button
            class="version"
            type="button"
            title="双击查看版本详情"
            aria-label=${`appkeeper 版本 ${this.versionLabel()}，双击查看版本详情`}
            aria-haspopup="dialog"
            aria-expanded=${String(this.versionDialogOpen)}
            @dblclick=${() => this.openVersionDialog()}
            @keydown=${(e: KeyboardEvent) => this.onVersionKeydown(e)}
          >
            ${this.versionLabel()}
          </button>
          <div class="theme-switch" role="group" aria-label="明暗主题">
            ${THEME_MODES.map(
              (mode) => html`
                <button
                  type="button"
                  class="theme-btn"
                  data-mode=${mode}
                  aria-pressed=${String(this.themeMode === mode)}
                  aria-label=${`主题：${THEME_LABELS[mode]}`}
                  title=${THEME_LABELS[mode]}
                  @click=${() => this.selectTheme(mode)}
                >
                  ${THEME_LABELS[mode]}
                </button>
              `,
            )}
          </div>
        </div>
        <button
          class="nav-toggle"
          type="button"
          aria-expanded=${String(this.navOpen)}
          aria-controls="ak-nav-tree"
          aria-label=${`导航菜单，当前：${this.currentNavLabel()}`}
          @click=${() => this.toggleNav()}
          @keydown=${(e: KeyboardEvent) => this.onNavToggleKeydown(e)}
        >
          <span class="chevron" aria-hidden="true"
            >${icon(this.navOpen ? 'chevron-down' : 'chevron-right')}</span
          >
          <span class="nav-current">${this.currentNavLabel()}</span>
        </button>
        ${this.navOpen
          ? html`<div class="nav-scrim" @click=${() => this.closeNav()}></div>`
          : nothing}
        ${this.navCollapsed
          ? html`<div class="rail" role="group" aria-label="应用快捷导航">
              ${apps.map(
                (app) => html`<a
                  class="rail-node"
                  href=${`/app/${encodeURIComponent(app.name)}`}
                  data-app=${app.name}
                  data-active=${app.name === selectedApp}
                  title=${app.name}
                  aria-label=${app.name}
                  >${app.name.slice(0, 2)}</a
                >`,
              )}
              ${standalonePrograms.map(
                (p) => html`<a
                  class="rail-node"
                  href=${`/program/${encodeURIComponent(p.name)}`}
                  data-program=${p.name}
                  data-active=${this.routeId === 'standalone' && p.name === selectedProgram}
                  title=${p.name}
                  aria-label=${p.name}
                  >${p.name.slice(0, 2)}</a
                >`,
              )}
            </div>`
          : nothing}
        <ak-console-tree
          class="tree"
          id="ak-nav-tree"
          .apps=${apps}
          .standalonePrograms=${standalonePrograms}
          selectedApp=${selectedApp}
          selectedProgram=${selectedProgram}
          @click=${() => this.closeNav()}
        ></ak-console-tree>
      </nav>
      <main>
        <ak-overview-bar></ak-overview-bar>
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
        <div class="outlet" data-route=${this.routeId}>
          ${this.routeId === 'standalone'
            ? html`<ak-program-detail
                .app=${''}
                .program=${decodeURIComponent(this.params['program'] ?? '')}
              ></ak-program-detail>`
            : this.routeId === 'program'
              ? html`<ak-program-detail
                  .app=${decodeURIComponent(this.params['app'] ?? '')}
                  .program=${decodeURIComponent(this.params['program'] ?? '')}
                ></ak-program-detail>`
              : this.routeId === 'app'
                ? html`<ak-app-overview
                    .app=${decodeURIComponent(this.params['app'] ?? '')}
                  ></ak-app-overview>`
                : html`<ak-dashboard></ak-dashboard>`}
        </div>
      </main>
      ${this.versionDialogOpen
        ? html`<ak-version-dialog
            .daemon=${doc?.daemon ?? null}
            .programCount=${doc?.programs.length ?? 0}
            @ak-version-closed=${() => void this.closeVersionDialog()}
          ></ak-version-dialog>`
        : nothing}
      <!-- Custom-action results live at the shell layer so they survive
           route changes until dismissed (webui-ui: 结果面板跨路由保留). -->
      <ak-action-results></ak-action-results>
      <ak-credential-gate></ak-credential-gate>
    `
  }
}
