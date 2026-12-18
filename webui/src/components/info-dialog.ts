/**
 * Console info dialog (brand-info-popup D1): what this binary is — version,
 * git commit, build time, target platform and rustc — plus where the daemon it
 * is talking to lives and how long it has been up. It replaced the old "about
 * appkeeper" dialog: the same content, a name that says what it now carries
 * (the one place for low-frequency metadata), and one popup shared by the
 * brand's info icon and the version slot's double-click.
 *
 * A native `<dialog>` opened with `showModal()`; environments without it (the
 * unit-test DOM) fall back to the plain `open` attribute so nothing in the
 * tests depends on modal support. Closing (button or Esc) dispatches
 * `ak-info-closed` (composed) so the shell can drop the element and hand
 * focus back to the trigger that opened it.
 */

import { LitElement, css, html, nothing } from 'lit'
import { customElement, property, state } from 'lit/decorators.js'
import type { DaemonInfo } from '../lib/types.js'
import { formatUptime } from '../lib/format.js'
import { getThemeMode, setThemeMode, type ThemeMode } from '../theme.js'
import { icon } from './icons.js'

/** Theme-mode labels for the appearance segment (brand-info-popup D5). */
const THEME_LABELS: Record<ThemeMode, string> = {
  system: '跟随系统',
  dark: '暗',
  light: '亮',
}
const THEME_MODES: ThemeMode[] = ['system', 'dark', 'light']

/** RFC 3339 UTC → local time; `unknown`/unparseable input is shown verbatim. */
export function formatBuiltAt(raw: string): string {
  const text = raw.trim()
  if (text === '' || text === 'unknown') return 'unknown'
  const date = new Date(text)
  if (Number.isNaN(date.getTime())) return text
  const pad = (n: number): string => String(n).padStart(2, '0')
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
  )
}

@customElement('ak-info-dialog')
export class AkInfoDialog extends LitElement {
  /** Daemon projection; `null` means "never connected" (offline placeholder). */
  @property({ attribute: false }) daemon: DaemonInfo | null = null
  /** Programs in the projection — shown next to the daemon's app count. */
  @property({ type: Number }) programCount = 0

  /**
   * Theme mode owned by this dialog (brand-info-popup D5): it is the only
   * host of the switch, so the shell keeps no parallel copy. Reads and
   * writes still go through theme.ts alone.
   */
  @state() private themeMode: ThemeMode = getThemeMode()

  /** Set while closing: Esc reaches both the keydown and the native `cancel`
   * handler in real browsers, and the shell must only be told once. */
  private closing = false

  private onCancel = (e: Event): void => {
    // Esc: close ourselves so the shell converges in every environment.
    e.preventDefault()
    this.close()
  }

  private onKeydown = (e: KeyboardEvent): void => {
    if (e.key !== 'Escape') return
    e.preventDefault()
    this.close()
  }

  protected firstUpdated(): void {
    const dialog = this.dialogEl
    if (!dialog) return
    try {
      if (typeof dialog.showModal === 'function') dialog.showModal()
      else dialog.setAttribute('open', '')
    } catch {
      // Not connected to a document / modal unsupported: still show content.
      dialog.setAttribute('open', '')
    }
    this.renderRoot.querySelector<HTMLButtonElement>('.close')?.focus()
  }

  private get dialogEl(): HTMLDialogElement | null {
    return this.renderRoot.querySelector('dialog')
  }

  /** Close the dialog and tell the shell to drop it (focus return is its job). */
  close(): void {
    if (this.closing) return
    this.closing = true
    const dialog = this.dialogEl
    if (dialog) {
      try {
        if (typeof dialog.close === 'function') dialog.close()
      } finally {
        dialog.removeAttribute('open')
      }
    }
    this.dispatchEvent(new CustomEvent('ak-info-closed', { bubbles: true, composed: true }))
  }

  /** Persist + apply the chosen mode; the same theme.ts path the shell used. */
  private selectTheme(mode: ThemeMode): void {
    setThemeMode(mode)
    this.themeMode = getThemeMode()
  }

  /**
   * One dt/dd pair. `field` marks a value that needs its own styling hook —
   * the config source path wraps in full instead of being clipped
   * (brand-info-popup D6), so the e2e and the unit test can find it.
   */
  private row(label: string, value: string, opts: { title?: string; field?: string } = {}): unknown {
    return html`<dt>${label}</dt>
      <dd title=${opts.title ?? ''} data-field=${opts.field ?? nothing}>${value}</dd>`
  }

  render(): unknown {
    const daemon = this.daemon
    return html`
      <dialog
        aria-labelledby="ak-info-title"
        @cancel=${this.onCancel}
        @keydown=${this.onKeydown}
      >
        <header>
          <h2 id="ak-info-title">控制台信息</h2>
          <button class="close" type="button" aria-label="关闭" @click=${() => this.close()}>
            ${icon('close')}
          </button>
        </header>
        ${daemon
          ? html`
              <section aria-labelledby="ak-info-build">
                <h3 id="ak-info-build">构建</h3>
                <dl>
                  ${this.row('版本', daemon.version)}
                  ${this.row('git 提交', daemon.build.git_commit)}
                  ${this.row('构建时间', formatBuiltAt(daemon.build.built_at), {
                    title: daemon.build.built_at,
                  })}
                  ${this.row('目标平台', daemon.build.target)}
                  ${this.row('Rust 版本', daemon.build.rustc)}
                </dl>
              </section>
              <section aria-labelledby="ak-info-runtime">
                <h3 id="ak-info-runtime">运行</h3>
                <dl>
                  ${this.row('控制端点', daemon.socket)}
                  ${this.row('配置来源', daemon.config_source, { field: 'config' })}
                  ${this.row('运行时长', formatUptime(daemon.uptime_secs))}
                  ${this.row('应用 / 程序', `${daemon.apps} / ${this.programCount}`)}
                </dl>
              </section>
            `
          : html`<p class="offline">当前未连接守护进程</p>`}
        <section aria-labelledby="ak-info-appearance">
          <h3 id="ak-info-appearance">外观</h3>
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
        </section>
      </dialog>
    `
  }

  static styles = css`
    dialog {
      width: min(520px, calc(100vw - 32px));
      max-height: calc(100vh - 32px);
      box-sizing: border-box;
      padding: var(--ak-space-5, 20px);
      border: 1px solid var(--ak-border, #2a2f45);
      border-radius: var(--ak-radius-lg, 12px);
      background: var(--ak-surface, #141826);
      color: var(--ak-text, #e8ebf5);
      box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
    }
    dialog::backdrop {
      background: rgba(8, 10, 18, 0.62);
    }
    header {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: var(--ak-space-3, 12px);
      margin-bottom: var(--ak-space-4, 16px);
    }
    h2 {
      margin: 0;
      font-size: var(--ak-fs-lg, 16px);
      color: var(--ak-text-bright, #f3f5ff);
    }
    h3 {
      margin: 0 0 var(--ak-space-2, 8px);
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text-dim);
    }
    section + section {
      margin-top: var(--ak-space-4, 16px);
    }
    dl {
      display: grid;
      grid-template-columns: max-content minmax(0, 1fr);
      gap: var(--ak-space-1, 4px) var(--ak-space-4, 16px);
      margin: 0;
      font-size: var(--ak-fs-sm, 13px);
    }
    dt {
      color: var(--ak-text-dim, #9aa3bd);
    }
    dd {
      margin: 0;
      min-width: 0;
      overflow-wrap: anywhere;
      font-family: var(--ak-font-mono);
      color: var(--ak-text, #e8ebf5);
    }
    /* The config source is a path, not a metric: it wraps in full inside its
       minmax(0, 1fr) track instead of being clipped or ellipsised
       (brand-info-popup D6). */
    dd[data-field='config'] {
      overflow-wrap: anywhere;
    }
    .offline {
      margin: 0;
      font-size: var(--ak-fs-sm, 13px);
      color: var(--ak-text-dim, #9aa3bd);
    }
    /* The three-way appearance control (brand-info-popup D5): the only theme
       entry now that the brand slot no longer carries a switch. Self-drawn
       segment, 32px control height, 12px labels. */
    .theme-switch {
      display: inline-flex;
      gap: 2px;
      padding: 2px;
      border: 1px solid var(--ak-border, #2a2f45);
      border-radius: var(--ak-radius-full, 999px);
      background: var(--ak-surface-2, #0e1220);
      box-sizing: border-box;
    }
    .theme-btn {
      appearance: none;
      border: none;
      background: none;
      color: var(--ak-text-dim, #9aa3bd);
      font: inherit;
      font-size: var(--ak-fs-xs, 12px);
      line-height: 1;
      padding: 0 var(--ak-space-2, 8px);
      min-height: calc(var(--ak-control-h, 32px) - 8px);
      border-radius: var(--ak-radius-full, 999px);
      cursor: pointer;
    }
    .theme-btn:hover {
      color: var(--ak-text, #e8ebf5);
    }
    .theme-btn[aria-pressed='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover, #a5abff);
    }
    .theme-btn:focus-visible {
      outline: var(--ak-focus-ring, 1px solid #7c86ff);
      outline-offset: 2px;
    }
    .close {
      flex: 0 0 auto;
      display: grid;
      place-items: center;
      width: 26px;
      height: 26px;
      padding: 0;
      border: 1px solid var(--ak-border, #2a2f45);
      border-radius: var(--ak-radius-sm, 6px);
      background: var(--ak-surface-2, #0e1220);
      color: inherit;
      font: inherit;
      cursor: pointer;
    }
    .close:focus-visible {
      outline: var(--ak-focus-ring, 1px solid #7c86ff);
      outline-offset: 2px;
    }
  `
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-info-dialog': AkInfoDialog
  }
}
