// @vitest-environment happy-dom
//
// webui-ui: 全局程序总览 / App 概况 — one application card serves both routes
// (design D7). The head carries the identity (name, desc, program count, the
// per-status distribution) and an optional tools slot; the body is filled by
// the caller with the shared program table, so column widths never drift.

import { afterEach, describe, expect, it } from 'vitest'
import './app-card.js'
import { AkAppCard, cardStateCounts } from './app-card.js'
import type { ProgramInfo } from '../lib/types.js'

function program(name: string, state = 'running'): ProgramInfo {
  return {
    app: 'demo',
    name,
    state,
    pid: state === 'running' ? 1 : null,
    unhealthy: false,
    uptime_secs: 10,
    total_exits: 0,
    restart_backoff: 0,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: null,
    mem_bytes: null,
    log_rate: {
      out: { w1: 0, w10: 0, w60: 0, w300: 0 },
      err: { w1: 0, w10: 0, w60: 0, w300: 0 },
    },
    command: 'sleep 300',
    args: [],
    work_dir: '',
  }
}

describe('cardStateCounts', () => {
  it('counts per state, problem states first, zero counts omitted', () => {
    const counts = cardStateCounts([
      program('a', 'running'),
      program('b', 'running'),
      program('c', 'backoff'),
      program('d', 'fatal'),
    ])
    expect(counts).toEqual([
      { state: 'fatal', label: '故障', count: 1 },
      { state: 'backoff', label: '退避中', count: 1 },
      { state: 'running', label: '运行中', count: 2 },
    ])
  })

  it('keeps an unknown slug visible instead of dropping it', () => {
    expect(cardStateCounts([program('a', 'queued-ish')])).toEqual([
      { state: 'queued-ish', label: 'queued-ish', count: 1 },
    ])
  })
})

describe('ak-app-card', () => {
  afterEach(() => {
    document.body.innerHTML = ''
  })

  async function mount(props: Partial<AkAppCard> = {}): Promise<AkAppCard> {
    const el = document.createElement('ak-app-card') as AkAppCard
    el.heading = 'shop-web'
    el.app = 'shop-web'
    el.programs = [program('web'), program('worker', 'backoff')]
    Object.assign(el, props)
    document.body.appendChild(el)
    await el.updateComplete
    return el
  }

  it('heads the card with the app name, desc, count and status distribution', async () => {
    const el = await mount({
      desc: '面向顾客的前端',
      programs: [program('web'), program('worker', 'backoff'), program('cron', 'fatal')],
    })
    expect(el.shadowRoot!.querySelector('.card-title')!.textContent?.trim()).toBe('shop-web')
    expect(el.shadowRoot!.querySelector('.card-title')!.getAttribute('title')).toBe(
      'shop-web — 面向顾客的前端',
    )
    expect(el.shadowRoot!.querySelector('.card-desc')!.textContent).toBe('面向顾客的前端')
    expect(el.shadowRoot!.querySelector('.count')!.textContent?.trim()).toBe('3 个程序')

    const items = [...el.shadowRoot!.querySelectorAll('.dist-item')]
    expect(items.map((i) => i.getAttribute('data-state'))).toEqual(['fatal', 'backoff', 'running'])
    expect(items.map((i) => i.querySelector('.k')!.textContent)).toEqual([
      '故障',
      '退避中',
      '运行中',
    ])
    expect(items.map((i) => i.querySelector('.n')!.textContent)).toEqual(['1', '1', '1'])
    // The distribution is readable without colour.
    expect(items[0]!.getAttribute('aria-label')).toBe('故障 1 个程序')
    expect(el.shadowRoot!.querySelector('.card')!.getAttribute('data-app')).toBe('shop-web')
    el.remove()
  })

  it('renders no desc line when none is declared', async () => {
    const el = await mount({ desc: '' })
    expect(el.shadowRoot!.querySelector('.card-desc')).toBeNull()
    expect(el.shadowRoot!.querySelector('.card-title')!.getAttribute('title')).toBe('shop-web')
    el.remove()
  })

  it('titles a standalone card 散装程序 and never forges an app name', async () => {
    const el = await mount({ app: '', heading: '散装程序', programs: [program('agent')] })
    expect(el.shadowRoot!.querySelector('.card')!.getAttribute('data-app')).toBe('standalone')
    expect(el.shadowRoot!.querySelector('.card-title')!.textContent?.trim()).toBe('散装程序')
    el.remove()
  })

  it('exposes a tools slot in the head for the surface-owned switch', async () => {
    const el = await mount()
    expect(el.shadowRoot!.querySelector('.card-head slot[name="tools"]')).not.toBeNull()
    const tools = document.createElement('button')
    tools.setAttribute('slot', 'tools')
    el.appendChild(tools)
    await el.updateComplete
    expect(el.querySelector('[slot="tools"]')).not.toBeNull()
    el.remove()
  })

  it('colours only the distribution dots and never the card surface', () => {
    const cssText = (AkAppCard.styles as unknown as { cssText: string }).cssText
    // Status hues stay on the dot selectors...
    expect(cssText).toMatch(/\.dist-item\[data-state='running'\] \.dot\s*\{[^}]*background/)
    expect(cssText).toMatch(/\.dist-item\[data-state='fatal'\] \.dot\s*\{[^}]*background/)
    // ...while the words and the card keep neutral tokens
    // (webui-visual-system: 卡片头状态分布不染文字).
    expect(cssText).toMatch(/\.dist-item \.k\s*\{[^}]*var\(--ak-text-dim\)/)
    expect(cssText).not.toMatch(/\.card\s*\{[^}]*status-/)
    expect(cssText).not.toMatch(/\.card-title\s*\{[^}]*status-/)
    // Long names truncate on one line with their own title hint.
    expect(cssText).toMatch(/\.card-title\s*\{[^}]*text-overflow:\s*ellipsis/)
  })
})
