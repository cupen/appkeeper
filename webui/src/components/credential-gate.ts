/**
 * The credential gate: a modal token prompt shown ONLY while the console
 * reports `prompting` (i.e. the server actually answered 401). With no
 * `webui.auth_token` configured this element renders nothing at all, so the
 * unconfigured console is byte-for-byte the console it was before.
 *
 * The token lives in one local variable for the lifetime of the input and is
 * handed straight to the exchange request — never stored, never in the URL,
 * never logged. (Only the bootstrap token from an `ak webui` launch URL is
 * persisted; this gate never writes storage.)
 */

import { LitElement, css, html } from 'lit'
import { customElement, property, state } from 'lit/decorators.js'
import {
  cancelCredential,
  onAuthChange,
  storedTokenRejected,
  submitToken,
} from '../lib/credentials.js'
import { consoleStore, type ConsoleStore } from '../lib/store.js'
import type { ConsoleMode } from '../lib/types.js'

@customElement('ak-credential-gate')
export class AkCredentialGate extends LitElement {
  @state() private open = false
  @state() private busy = false
  @state() private failed = false
  /** The stored token was rejected: tell the operator to run `ak webui`. */
  @state() private expired = false

  // @state is load-bearing: the submit button's ?disabled binding reads it,
  // and without it input events never re-render the button.
  @state() private token = ''
  private unsubscribe: (() => void) | null = null
  private unsubscribeStore: (() => void) | null = null

  /**
   * The serving host, read from the shared store's `/api/mode` probe: only
   * `dev` changes the expiry hint (there is no `ak webui` to run there).
   * Injectable for tests like every other component.
   */
  @property({ attribute: false }) store: ConsoleStore = consoleStore
  @state() private mode: ConsoleMode = 'daemon'

  static styles = css`
    :host {
      display: contents;
    }
    .scrim {
      position: fixed;
      inset: 0;
      display: grid;
      place-items: center;
      background: rgba(8, 10, 18, 0.62);
      z-index: 90;
    }
    .panel {
      width: min(420px, calc(100vw - 32px));
      padding: var(--ak-space-5, 20px);
      border-radius: var(--ak-radius-lg, 12px);
      border: 1px solid var(--ak-border, #2a2f45);
      background: var(--ak-surface, #141826);
      color: var(--ak-text, #e8ebf5);
      box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
    }
    h2 {
      margin: 0 0 var(--ak-space-2);
      font-size: var(--ak-fs-lg, 16px);
    }
    p {
      margin: 0 0 var(--ak-space-3);
      font-size: var(--ak-fs-sm, 13px);
      line-height: 1.5;
      color: var(--ak-text-dim, #9aa3bd);
    }
    label {
      display: block;
      font-size: var(--ak-fs-xs, 12px);
      margin-bottom: 6px;
      color: var(--ak-text-dim, #9aa3bd);
    }
    input {
      width: 100%;
      box-sizing: border-box;
      padding: 8px 10px;
      font: inherit;
      color: inherit;
      background: var(--ak-surface-2, #0e1220);
      border: 1px solid var(--ak-border, #2a2f45);
      border-radius: var(--ak-radius-sm, 6px);
    }
    .row {
      display: flex;
      justify-content: flex-end;
      gap: var(--ak-space-2);
      margin-top: var(--ak-space-4);
    }
    button {
      font: inherit;
      padding: 7px 14px;
      border-radius: var(--ak-radius-sm, 6px);
      border: 1px solid var(--ak-border, #2a2f45);
      background: var(--ak-surface-2, #0e1220);
      color: inherit;
      cursor: pointer;
    }
    button.primary {
      background: var(--ak-accent, #5b64f2);
      border-color: transparent;
      color: #fff;
    }
    button[disabled] {
      opacity: 0.55;
      cursor: not-allowed;
    }
    .error {
      margin-top: var(--ak-space-2);
      font-size: var(--ak-fs-xs, 12px);
      color: var(--ak-danger, #f0616d);
    }
    .expired {
      margin-bottom: 14px;
      color: var(--ak-danger, #f0616d);
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.open = false
    this.mode = this.store.consoleMode
    // The mode probe resolves after mount; re-read it so an expiry shown in
    // dev mode names the right command.
    this.unsubscribeStore = this.store.subscribe(() => {
      this.mode = this.store.consoleMode
    })
    this.unsubscribe = onAuthChange((state) => {
      if (state === 'prompting') {
        this.token = ''
        this.failed = false
        this.expired = storedTokenRejected()
      }
      this.open = state === 'prompting'
    })
  }

  disconnectedCallback(): void {
    this.unsubscribeStore?.()
    this.unsubscribeStore = null
    this.unsubscribe?.()
    this.unsubscribe = null
    super.disconnectedCallback()
  }

  private async submit(e: Event): Promise<void> {
    e.preventDefault()
    if (this.busy) return
    this.busy = true
    const token = this.token
    // Drop our copy before awaiting; only the request holds it now.
    this.token = ''
    const ok = await submitToken(token)
    this.busy = false
    this.failed = !ok
    if (ok) this.token = ''
  }

  private cancel(): void {
    this.token = ''
    cancelCredential()
  }

  private onInput(e: Event): void {
    this.token = (e.target as HTMLInputElement).value
    this.failed = false
  }

  render() {
    if (!this.open) return html``
    return html`
      <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="ak-gate-title">
        <form class="panel" @submit=${(e: Event) => void this.submit(e)}>
          <h2 id="ak-gate-title">控制台需要凭据</h2>
          <p>
            该控制台配置了 <code>[webui] auth_token</code>。粘贴 token 后会换取一个会话
            cookie（HttpOnly）；手工输入的 token 不会被浏览器保存。
          </p>
          ${this.expired
            ? html`<p class="expired">
                ${this.mode === 'dev'
                  ? html`token 已失效，请从 <code>ak dev</code> 终端重新获取 URL
                    （或重启 <code>ak dev</code>）`
                  : html`token 已失效，请重新执行 <code>ak webui</code>`}
              </p>`
            : ''}
          <label for="ak-gate-token">token</label>
          <input
            id="ak-gate-token"
            type="password"
            autocomplete="off"
            spellcheck="false"
            .value=${this.token}
            @input=${(e: Event) => this.onInput(e)}
          />
          ${this.failed ? html`<div class="error">token 不被接受，请重试。</div>` : ''}
          <div class="row">
            <button type="button" @click=${() => this.cancel()}>取消</button>
            <button type="submit" class="primary" ?disabled=${this.busy || !this.token.trim()}>
              ${this.busy ? '验证中…' : '进入'}
            </button>
          </div>
        </form>
      </div>
    `
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-credential-gate': AkCredentialGate
  }
}
