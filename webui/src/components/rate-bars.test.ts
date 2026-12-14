// @vitest-environment happy-dom
//
// webui-overview-redesign 4.1: the four-window rate mini-chart — 1s / 10s /
// 1min / 5min, output and error side by side, every window's number readable
// as text (webui-ui: 详情页四窗口对比).

import { describe, expect, it } from 'vitest'
import { AkRateBars, RATE_WINDOWS, rateBarColumns } from './rate-bars.js'
import type { LogRates } from '../lib/types.js'

const RATES: LogRates = {
  out: { w1: 4, w10: 8, w60: 2, w300: 1 },
  err: { w1: 0, w10: 2, w60: 1, w300: 0 },
}

describe('rateBarColumns (webui-overview-redesign D8)', () => {
  it('lists the four windows in ascending order', () => {
    expect(RATE_WINDOWS.map((w) => w.label)).toEqual(['1s', '10s', '1m', '5m'])
  })

  it('scales both streams against the largest rate in the set', () => {
    const columns = rateBarColumns(RATES)
    // Peak is the 10s output rate (8) → the tallest bar is the full box.
    expect(columns.map((c) => c.outHeight)).toEqual([10, 20, 5, 3])
    expect(columns.map((c) => c.errHeight)).toEqual([1, 5, 3, 1])
  })

  it('keeps a baseline tick for a zero rate instead of collapsing the column', () => {
    const columns = rateBarColumns({ out: { w1: 0, w10: 0, w60: 0, w300: 0 }, err: { w1: 0, w10: 0, w60: 0, w300: 0 } })
    for (const c of columns) {
      expect(c.outHeight).toBe(1)
      expect(c.errHeight).toBe(1)
    }
  })

  it('treats a missing projection as all zeros', () => {
    expect(rateBarColumns(null).map((c) => c.out)).toEqual([0, 0, 0, 0])
  })
})

describe('ak-rate-bars element', () => {
  it('renders one labelled column per window with both readable values', async () => {
    const el = document.createElement('ak-rate-bars') as AkRateBars
    el.rates = RATES
    document.body.appendChild(el)
    await el.updateComplete

    const columns = [...el.shadowRoot!.querySelectorAll('.window')]
    expect(columns.map((c) => c.getAttribute('data-window'))).toEqual(['1s', '10s', '1m', '5m'])
    for (const column of columns) {
      expect(column.querySelector('.label')!.textContent).toBe(column.getAttribute('data-window'))
      // The number is real text, not only a bar height.
      expect(column.querySelector('.value')!.textContent).toMatch(/^\d+(\.\d+)?\/s$/)
      expect(column.getAttribute('title')).toContain('输出')
      expect(column.getAttribute('title')).toContain('错误')
      expect(column.querySelectorAll('.bar[aria-hidden]')).toHaveLength(0)
    }
    // Bars are decorative: the group of bars is hidden from assistive tech.
    expect(el.shadowRoot!.querySelectorAll('.bars[aria-hidden="true"]')).toHaveLength(4)
    expect(el.shadowRoot!.querySelector('.windows')!.getAttribute('role')).toBe('group')
    el.remove()
  })

  it('labels the group for assistive tech', async () => {
    const el = document.createElement('ak-rate-bars') as AkRateBars
    el.rates = RATES
    el.label = '日志速率四窗口对比'
    document.body.appendChild(el)
    await el.updateComplete
    expect(el.shadowRoot!.querySelector('.windows')!.getAttribute('aria-label')).toBe(
      '日志速率四窗口对比',
    )
    el.remove()
  })

  it('draws both streams from status tokens (webui-visual-system: 状态色只用于指示器)', () => {
    const cssText = (AkRateBars.styles as unknown as { cssText: string }).cssText
    expect(cssText).toContain('var(--ak-accent)')
    expect(cssText).toContain('var(--ak-status-failed)')
    expect(cssText).not.toMatch(/#[0-9a-fA-F]{3,6}\b/)
  })
})
