// @vitest-environment happy-dom
/**
 * Info dialog audit (brand-info-popup D1): complete metadata, the
 * `unknown` degradation, the offline placeholder, and every close path.
 * Nothing here depends on `showModal()` — the component falls back to the
 * plain `open` attribute, which is what these assertions read.
 */

import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { AkInfoDialog, formatBuiltAt } from './info-dialog.js'
import type { DaemonInfo } from '../lib/types.js'

function daemon(overrides: Partial<DaemonInfo> = {}): DaemonInfo {
  return {
    version: '0.1.0',
    build: {
      git_commit: '02d37e02dedc-dirty',
      built_at: '2026-01-01T00:00:00Z',
      target: 'x86_64-unknown-linux-gnu',
      rustc: 'rustc 1.99.1 (58cf8f9c3 2026-10-13)',
    },
    socket: '/run/appkeeper/1000/ak.sock',
    port: 0,
    apps: 2,
    system: { cpu_percent: 5, mem_used_bytes: 1, mem_total_bytes: 2 },
    monitor_interval: 1,
    uptime_secs: 90,
    config_source: '/etc/appkeeper/appkeeper.toml',
    log_buffer_bytes: 2 * 1024 * 1024,
    ...overrides,
  }
}

function mount(input: DaemonInfo | null, programCount = 0): AkInfoDialog {
  const el = document.createElement('ak-info-dialog') as AkInfoDialog
  el.daemon = input
  el.programCount = programCount
  document.body.appendChild(el)
  return el
}

function dialogOf(el: AkInfoDialog): HTMLDialogElement {
  return el.shadowRoot!.querySelector('dialog')!
}

function textOf(el: AkInfoDialog): string {
  return el.shadowRoot!.textContent!.replace(/\s+/g, ' ')
}

const pad = (n: number): string => String(n).padStart(2, '0')

afterEach(() => {
  document.body.innerHTML = ''
})

describe('ak-info-dialog', () => {
  it('opens as a dialog and lists build and runtime facts', async () => {
    const el = mount(daemon(), 3)
    await el.updateComplete

    expect(dialogOf(el).hasAttribute('open')).toBe(true)
    expect(textOf(el)).toContain('控制台信息')
    // Opening moves focus to the close button (webui-ui: 键盘与关闭).
    expect(el.shadowRoot!.activeElement).toBe(el.shadowRoot!.querySelector('.close'))

    // Build section: version, commit, time (raw UTC in the tooltip), target, rustc.
    expect(textOf(el)).toContain('0.1.0')
    expect(textOf(el)).toContain('02d37e02dedc-dirty')
    expect(textOf(el)).toContain('x86_64-unknown-linux-gnu')
    expect(textOf(el)).toContain('rustc 1.99.1 (58cf8f9c3 2026-10-13)')
    expect(el.shadowRoot!.querySelector('dd[title="2026-01-01T00:00:00Z"]')).toBeTruthy()

    // Runtime section wired to the projection.
    expect(textOf(el)).toContain('/run/appkeeper/1000/ak.sock')
    expect(textOf(el)).toContain('/etc/appkeeper/appkeeper.toml')
    expect(textOf(el)).toContain('1m 30s')
    expect(textOf(el)).toContain('2 / 3')
    el.remove()
  })

  it('renders build time in the local timezone', async () => {
    const el = mount(daemon({ build: { git_commit: 'x', built_at: '2026-01-01T00:00:00Z', target: 't', rustc: 'r' } }))
    await el.updateComplete
    const d = new Date('2026-01-01T00:00:00Z')
    const local =
      `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ` +
      `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
    expect(textOf(el)).toContain(local)
    el.remove()
  })

  it('shows `unknown` fields verbatim instead of hiding them', async () => {
    const el = mount(
      daemon({
        build: {
          git_commit: 'unknown',
          built_at: 'unknown',
          target: 'unknown',
          rustc: 'unknown',
        },
      }),
    )
    await el.updateComplete
    const values = [...el.shadowRoot!.querySelectorAll('dd')].map((dd) => dd.textContent!.trim())
    expect(values.filter((v) => v === 'unknown')).toHaveLength(4)
    el.remove()
  })

  it('renders only the offline notice when no projection exists', async () => {
    const el = mount(null)
    await el.updateComplete
    expect(dialogOf(el).hasAttribute('open')).toBe(true)
    expect(textOf(el)).toContain('当前未连接守护进程')
    // No fabricated build/runtime tables: only the appearance section stays,
    // with no invented version / config values (brand-info-popup 2.4).
    const sections = [...el.shadowRoot!.querySelectorAll('section')]
    expect(sections).toHaveLength(1)
    expect(sections[0]!.getAttribute('aria-labelledby')).toBe('ak-info-appearance')
    expect(el.shadowRoot!.querySelectorAll('dl')).toHaveLength(0)
    expect(el.shadowRoot!.querySelectorAll('dt')).toHaveLength(0)
    expect(el.shadowRoot!.querySelectorAll('dd')).toHaveLength(0)
    // The offline notice is the only prose; no version slot leaks in.
    expect(el.shadowRoot!.textContent).not.toContain('v0.1.0')
    // The appearance segment stays operable (webui-ui: 离线占位).
    expect(el.shadowRoot!.querySelectorAll('.theme-btn')).toHaveLength(3)
    el.remove()
  })

  // -- webui-brand-info-popup 2.2: three sections, full config path ----------

  it('organises build, runtime and appearance into three sections (2.2)', async () => {
    const longPath = '/etc/appkeeper/deployments/very/deeply/nested/folder/appkeeper.toml'
    const el = mount(daemon({ config_source: longPath }), 3)
    await el.updateComplete
    const sections = [...el.shadowRoot!.querySelectorAll('section')]
    expect(sections.map((s) => s.querySelector('h3')!.textContent!.trim())).toEqual([
      '构建',
      '运行',
      '外观',
    ])
    // The config source renders in full under its own hook — no clipping in
    // the markup (the CSS wraps, it never ellipsises).
    const config = el.shadowRoot!.querySelector('dd[data-field="config"]')!
    expect(config.textContent!.trim()).toBe(longPath)
    expect(config.closest('section')!.getAttribute('aria-labelledby')).toBe('ak-info-runtime')
    const css = (AkInfoDialog.styles as unknown as { cssText: string }).cssText
    expect(css).toMatch(/dd\[data-field='config'\]\s*\{[^}]*overflow-wrap:\s*anywhere/)
    expect(css).not.toMatch(/dd\[data-field='config'\]\s*\{[^}]*text-overflow/)
    el.remove()
  })

  it('closes from the close button, emits ak-info-closed and drops `open`', async () => {
    const el = mount(daemon())
    await el.updateComplete
    let closed = 0
    el.addEventListener('ak-info-closed', () => closed++)

    el.shadowRoot!.querySelector<HTMLButtonElement>('.close')!.click()
    await el.updateComplete

    expect(closed).toBe(1)
    expect(dialogOf(el).hasAttribute('open')).toBe(false)
    el.remove()
  })

  it('closes on Escape', async () => {
    const el = mount(daemon())
    await el.updateComplete
    let closed = 0
    el.addEventListener('ak-info-closed', () => closed++)

    dialogOf(el).dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await el.updateComplete

    expect(closed).toBe(1)
    expect(dialogOf(el).hasAttribute('open')).toBe(false)
    el.remove()
  })
})

describe('formatBuiltAt', () => {
  it('passes `unknown` and unparseable values through unchanged', () => {
    expect(formatBuiltAt('unknown')).toBe('unknown')
    expect(formatBuiltAt('not-a-date')).toBe('not-a-date')
    expect(formatBuiltAt('')).toBe('unknown')
  })

  it('converts RFC 3339 UTC to the same instant in local time', () => {
    const out = formatBuiltAt('2026-01-01T00:00:00Z')
    const d = new Date('2026-01-01T00:00:00Z')
    expect(out).toBe(
      `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ` +
        `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`,
    )
  })
})

// -- webui-brand-info-popup 2.3: appearance segment (theme switch) ----------

describe('info dialog appearance segment (2.3)', () => {
  beforeEach(() => {
    localStorage.clear()
    document.documentElement.classList.add('wa-dark')
  })

  afterEach(() => {
    localStorage.clear()
    document.documentElement.classList.add('wa-dark')
  })

  function themeBtn(el: AkInfoDialog, mode: string): HTMLButtonElement {
    return el.shadowRoot!.querySelector<HTMLButtonElement>(`.theme-btn[data-mode="${mode}"]`)!
  }

  it('offers system/dark/light inside the appearance section', async () => {
    const el = mount(daemon())
    await el.updateComplete
    const section = el.shadowRoot!.querySelector('#ak-info-appearance')!.closest('section')!
    const buttons = [...section.querySelectorAll<HTMLButtonElement>('.theme-btn')]
    expect(buttons.map((b) => b.dataset.mode)).toEqual(['system', 'dark', 'light'])
    for (const b of buttons) expect(b.getAttribute('aria-label')).toBeTruthy()
    expect(themeBtn(el, 'system').getAttribute('aria-pressed')).toBe('true')
    expect(themeBtn(el, 'dark').getAttribute('aria-pressed')).toBe('false')
    el.remove()
  })

  it('applies and persists the chosen mode through theme.ts', async () => {
    const el = mount(daemon())
    await el.updateComplete

    themeBtn(el, 'dark').click()
    await el.updateComplete
    expect(localStorage.getItem('ak:theme')).toBe('dark')
    expect(document.documentElement.classList.contains('wa-dark')).toBe(true)
    expect(themeBtn(el, 'dark').getAttribute('aria-pressed')).toBe('true')
    expect(themeBtn(el, 'system').getAttribute('aria-pressed')).toBe('false')

    themeBtn(el, 'light').click()
    await el.updateComplete
    expect(localStorage.getItem('ak:theme')).toBe('light')
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)
    expect(themeBtn(el, 'light').getAttribute('aria-pressed')).toBe('true')
    el.remove()
  })

  it('stays operable in the offline placeholder', async () => {
    const el = mount(null)
    await el.updateComplete
    expect(textOf(el)).toContain('当前未连接守护进程')
    themeBtn(el, 'light').click()
    await el.updateComplete
    expect(localStorage.getItem('ak:theme')).toBe('light')
    expect(document.documentElement.classList.contains('wa-dark')).toBe(false)
    el.remove()
  })
})
