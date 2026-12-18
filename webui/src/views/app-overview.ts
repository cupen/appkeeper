/**
 * App overview (webui-ui: App 概况): the app's programs in the shared
 * `ak-program-table` — name, status badge, restarts, uptime, CPU, memory and
 * the two log-rate columns, with the rate-window switch in the table's title
 * bar. Row-tail quick actions and row navigation come from the shared table,
 * so this page and the dashboard cannot drift apart. Not-running programs
 * show placeholders, never fake zeros; fatal rows are highlighted.
 *
 * Page title area keeps the app-level apply entry and the destructive
 * `移除应用` action (same control height/radius as any other button).
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, query, state } from 'lit/decorators.js'
import { ApiError } from '../lib/api.js'
import { ConsoleController, consoleStore, type ConsoleStore } from '../lib/store.js'
import type { ProgramInfo } from '../lib/types.js'
import { navigate } from '../router.js'
import { viewStyles } from '../styles/shared.js'
import '../components/app-card.js'
import '../components/program-table.js'
import '../components/rate-window.js'
import '../components/confirm.js'
import type { ProgramSelectDetail } from '../components/program-table.js'
import type { AkConfirm, ConfirmOutcomeDetail } from '../components/confirm.js'

@customElement('ak-app-overview')
export class AkAppOverview extends LitElement {
  @property() app = ''

  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  /** The shared confirmation layer for apply + removal (design D5). */
  @query('ak-confirm') private confirm!: AkConfirm

  private console: ConsoleController | null = null

  connectedCallback(): void {
    super.connectedCallback()
    this.console = new ConsoleController(this, this.store)
  }

  @state() private applying = false
  @state() private applyFeedback: { ok: boolean; text: string } | null = null
  @state() private removing = false
  @state() private removeFeedback: { ok: boolean; text: string } | null = null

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
      /* One page-head for every routed view: same structure, same control
         heights — the destructive action is not a different-sized control. */
      .page-head {
        margin-bottom: 0;
      }
      .head-actions {
        display: flex;
        align-items: center;
        gap: var(--ak-space-2);
        flex-wrap: wrap;
      }
      .title-row {
        display: flex;
        align-items: baseline;
        gap: var(--ak-space-2);
        min-width: 0;
        flex-wrap: wrap;
      }
      .app-id {
        color: var(--ak-text-dim);
        font-size: var(--ak-fs-sm);
        font-weight: 500;
      }
      /* The declared desc is shown in full under the title, line breaks kept. */
      .page-desc {
        margin: var(--ak-space-1) 0 0;
        color: var(--ak-text-dim);
        font-size: var(--ak-fs-sm);
        white-space: pre-wrap;
        max-width: 80ch;
      }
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
      .remove-strip {
        display: flex;
        align-items: flex-start;
        gap: var(--ak-space-2);
        padding: var(--ak-space-2) var(--ak-space-4);
        border-radius: var(--ak-radius-lg);
        border: 1px solid var(--ak-border);
        background: var(--ak-surface);
        font-size: var(--ak-fs-sm);
        color: var(--ak-text-dim);
        white-space: pre-wrap;
      }
      /* Tone in the border only: explanatory text keeps the regular token,
         so the strip never drops below 4.5:1
         (webui-visual-system: App 概况汇总提示条降噪). */
      .remove-strip[data-error='true'] {
        border-color: var(--ak-status-failed-border);
      }
      .remove-strip[data-ok='true'] {
        border-color: var(--ak-status-done-border);
      }
      .apply-strip {
        display: flex;
        align-items: center;
        gap: var(--ak-space-3);
        padding: var(--ak-space-2) var(--ak-space-4);
        /* Low-saturation summary strip: the accent lives in the border, the
           rows behind it are gone (webui-visual-system: App 概况汇总提示条降噪). */
        background: var(--ak-surface);
        border: 1px solid color-mix(in srgb, var(--ak-accent-strong, #6366f1) 45%, var(--ak-border));
        border-radius: var(--ak-radius-lg);
        font-size: var(--ak-fs-sm);
      }
      .apply-strip .count {
        color: var(--ak-text-bright);
        font-weight: 600;
      }
      .apply-strip button {
        display: inline-flex;
        align-items: center;
        height: var(--ak-control-h);
        padding: 0 var(--ak-space-3);
        box-sizing: border-box;
        margin-left: auto;
        border: 1px solid transparent;
        border-radius: var(--ak-radius-sm);
        background: var(--ak-accent-strong, #6366f1);
        color: var(--ak-accent-ink, #fff);
        font: inherit;
        font-weight: 600;
        font-size: var(--ak-fs-sm);
        cursor: pointer;
      }
      .apply-strip button:disabled {
        opacity: 0.55;
        cursor: default;
      }
      .apply-strip .feedback {
        color: var(--ak-text-dim);
        white-space: pre-wrap;
        max-width: 52ch;
        max-height: 8em;
        overflow-y: auto;
        font-size: var(--ak-fs-sm);
      }
      .apply-strip .feedback[data-error='true'] {
        color: var(--ak-status-failed, #ef4444);
      }
      ak-app-card,
      ak-program-table {
        display: block;
        min-width: 0;
      }
    `,
  ]

  private programsOf(app: string): ProgramInfo[] {
    return this.console?.snapshot.doc?.programs.filter((p) => p.app === app) ?? []
  }

  /**
   * `ak dev` host: removal and pending/apply do not exist there (server also
   * 403s them), so the entries are hidden rather than left to fail
   * (add-dev-webui 7.2).
   */
  private get devMode(): boolean {
    return this.console?.snapshot.mode === 'dev'
  }

  /** The app's own description (the owning record's `desc`); null when none
      of the projection rows carry one. */
  private appDescription(programs: ProgramInfo[]): string | null {
    return programs.find((p) => p.description)?.description ?? null
  }

  private pendingSet(): Set<string> {
    return new Set(
      (this.console?.snapshot.doc?.pending.programs ?? [])
        .filter((x) => x.app === this.app)
        .map((x) => x.program),
    )
  }

  /**
   * Open the console's own confirmation layer for the app-scoped apply
   * (design D5): the request names the scope (this app only) and the
   * `--restart` state, and nothing is sent before the confirm button.
   */
  private onApply(trigger: HTMLElement): void {
    if (this.applying) return
    const rect = trigger.getBoundingClientRect()
    this.confirm.open({
      kind: 'apply',
      title: `应用 app「${this.app}」的待应用变更（${this.pendingSet().size} 个程序）？`,
      details: [
        '范围：仅此应用（不影响其他应用）',
        '--restart 状态：关（变更的程序停止后以新定义重建；手动停止的保持停止）',
      ],
      confirmLabel: 'Apply 此应用',
      tone: 'accent',
      x: rect.left,
      y: rect.bottom + 4,
      trigger,
    })
  }

  private onConfirm = (e: Event): void => {
    const { request } = (e as CustomEvent<ConfirmOutcomeDetail>).detail
    if (request.kind === 'apply') void this.runApply()
    else if (request.kind === 'remove') void this.runRemove()
  }

  private async runApply(): Promise<void> {
    if (this.applying) return
    this.applying = true
    this.applyFeedback = null
    try {
      const r = await this.store.apply({ app: this.app })
      this.applyFeedback = { ok: true, text: r }
    } catch (e) {
      this.applyFeedback = { ok: false, text: String(e instanceof Error ? e.message : e) }
    } finally {
      this.applying = false
    }
  }

  /**
   * Remove the whole app (guard-remove-until-stopped). Confirmation states
   * the deletion boundary honestly: the registration goes away, an
   * `app_dir`-generated config file is deleted with it, an external
   * deployment config body is kept — and nothing is stopped for the user.
   * On success the app is gone immediately (no apply); a 409 keeps the page
   * and shows the daemon's blocking programs + the stop-first remedy.
   */
  private onRemove(trigger: HTMLElement): void {
    if (this.removing) return
    const programs = this.programsOf(this.app)
    const live = programs.filter(
      (p) => p.state === 'running' || p.state === 'starting' || p.state === 'backoff',
    )
    const liveNote = live.length
      ? `注意：当前仍有 ${live.length} 个程序未停止（${live
          .map((p) => `${p.name} ${p.state}`)
          .join(', ')}），移除会被拒绝；请先执行停止。`
      : null
    const rect = trigger.getBoundingClientRect()
    this.confirm.open({
      kind: 'remove',
      title: `移除 app「${this.app}」？`,
      details: [
        '将删除其注册记录；若配置位于 app_dir 内且由脚手架生成，该配置文件会一并删除；',
        '外部部署配置本体保留，日志文件不受影响。',
        '移除不会自动停止任何程序，也不影响其他应用。',
        ...(liveNote ? [liveNote] : []),
      ],
      confirmLabel: '移除应用',
      tone: 'danger',
      x: rect.left,
      y: rect.bottom + 4,
      trigger,
    })
  }

  private async runRemove(): Promise<void> {
    if (this.removing) return
    this.removing = true
    this.removeFeedback = null
    try {
      const r = await this.store.removeApp(this.app)
      const text = r.result
      this.removeFeedback = { ok: true, text }
      // The app no longer exists and this view is about to unmount, so carry
      // the success message across the navigation (the localized notice said
      // "no apply needed") and land on a still-resolving overview.
      this.store.setFlash(text, true)
      navigate(this.fallbackPath())
    } catch (e) {
      const msg = e instanceof ApiError || e instanceof Error ? e.message : String(e)
      // The daemon's own words already name the blockers and `ak stop <app>`;
      // the page (and its navigation entry) stays.
      this.removeFeedback = { ok: false, text: msg }
    } finally {
      this.removing = false
    }
  }

  /** Where to go once this app is gone: another app's overview, else the dashboard. */
  private fallbackPath(): string {
    const others = [
      ...new Set(
        (this.console?.snapshot.doc?.programs ?? [])
          .map((p) => p.app)
          // Standalone programs have no app (empty name): never a landing page.
          .filter((a) => a !== '' && a !== this.app),
      ),
    ].sort()
    const next = others[0]
    return next ? `/app/${encodeURIComponent(next)}` : '/'
  }

  private onProgramSelect(e: Event): void {
    const detail = (e as CustomEvent<ProgramSelectDetail>).detail
    if (!detail?.program) return
    navigate(
      `/app/${encodeURIComponent(this.app)}/program/${encodeURIComponent(detail.program)}`,
    )
  }

  render() {
    const programs = this.programsOf(this.app)
    const description = this.appDescription(programs)
    const dev = this.devMode
    const pendingSet = dev ? new Set<string>() : this.pendingSet()
    const fatal = programs.filter((p) => p.state === 'fatal')
    return html`
      <header class="page-head">
        <div>
          <div class="title-row">
            <h1 class="page-title" title=${description ?? nothing}>${this.app}</h1>
          </div>
          ${description ? html`<p class="page-desc">${description}</p>` : nothing}
          <p class="page-sub">${programs.length} 个程序</p>
        </div>
        ${dev
          ? nothing
          : html`<div class="head-actions">
              <button
                class="btn btn-danger"
                data-kind="remove"
                ?disabled=${this.removing}
                @click=${(e: Event) => this.onRemove(e.currentTarget as HTMLElement)}
                title="移除整个应用（不会自动停止程序；运行中的程序会阻止移除）"
              >
                ${this.removing ? '移除中…' : '移除应用'}
              </button>
            </div>`}
      </header>
      ${this.removeFeedback
        ? html`<div
            class="remove-strip"
            data-ok=${this.removeFeedback.ok}
            data-error=${!this.removeFeedback.ok}
            role=${this.removeFeedback.ok ? 'status' : 'alert'}
            aria-label="移除结果"
          >
            ${this.removeFeedback.text}
          </div>`
        : nothing}
      ${fatal.length > 0
        ? html`<div class="callout callout-error" role="alert">
            ${fatal.length} 个程序处于故障：${fatal.map((p) => p.name).join(', ')}
          </div>`
        : nothing}
      ${!dev && (pendingSet.size > 0 || this.applyFeedback)
        ? html`<div class="apply-strip" role="alert">
            <span><span class="count">${pendingSet.size}</span> 个程序配置有变化（待应用）</span>
            <button ?disabled=${this.applying} @click=${(e: Event) => this.onApply(e.currentTarget as HTMLElement)}>
              ${this.applying ? '应用中…' : 'Apply 此应用'}
            </button>
            ${this.applyFeedback
              ? html`<span class="feedback" data-error=${!this.applyFeedback.ok} role="status"
                  >${this.applyFeedback.text}</span
                >`
              : nothing}
          </div>`
        : nothing}
      <ak-app-card app=${this.app} heading="程序" .programs=${programs}>
        <ak-rate-window slot="tools"></ak-rate-window>
        <ak-program-table
          card
          .programs=${programs}
          .pending=${[...pendingSet]}
          .metrics=${this.store.metrics}
          .store=${this.store}
          emptyText="该应用没有声明任何程序"
          @program-select=${this.onProgramSelect}
        ></ak-program-table>
      </ak-app-card>
      <ak-confirm @ak-confirm=${this.onConfirm}></ak-confirm>
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-app-overview': AkAppOverview
  }
}
