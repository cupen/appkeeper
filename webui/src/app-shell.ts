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
import { scrollbarStyles } from './styles/shared.js'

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

@customElement('ak-app')
export class AkApp extends LitElement {
  private console = new ConsoleController(this, consoleStore)

  @state() private routeId: string = 'dashboard'
  /** About dialog visibility (show-build-version D3/D4). */
  @state() private versionDialogOpen = false

  private params: Record<string, string> = {}
  /** Set while a removal-driven redirect is queued (one shot). */
  private redirecting = false
  private onNavigateBound: () => void = () => {}
  private onClick: (e: MouseEvent) => void = () => {}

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
      nav {
        position: static;
        height: auto;
        width: auto;
        border-right: none;
        border-bottom: 1px solid var(--ak-border);
        padding: var(--ak-space-3) var(--ak-space-4);
      }
      main {
        /* Still the only horizontal padding, just tighter on narrow screens. */
        padding: var(--ak-space-3) var(--ak-space-4);
      }
      .version {
        display: none;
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
    this.onNavigate()
  }

  disconnectedCallback(): void {
    window.removeEventListener('popstate', this.onNavigateBound)
    document.removeEventListener('click', this.onClick)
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
    const { doc } = this.console.snapshot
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
      <nav aria-label="Primary">
        <div class="brand-block">
          <a class="brand" href="/">
            <span class="mark" aria-hidden="true">ak</span>
            <span class="name">appkeeper</span>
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
        </div>
        <ak-console-tree
          .apps=${apps}
          .standalonePrograms=${standalonePrograms}
          selectedApp=${selectedApp}
          selectedProgram=${selectedProgram}
        ></ak-console-tree>
      </nav>
      <main>
        <ak-overview-bar></ak-overview-bar>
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
