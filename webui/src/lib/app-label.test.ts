// app-id-name-desc 5.1: one helper pair decides the primary/secondary app
// label; routing and addressing always keep using the app id.

import { describe, expect, it } from 'vitest'
import { appLabel, appQualified, appSecondary, appTitle } from './app-label.js'
import type { ProgramInfo } from './types.js'

function program(overrides: Partial<ProgramInfo> = {}): ProgramInfo {
  return {
    app: 'shop-web',
    name: 'web',
    state: 'running',
    pid: 1,
    unhealthy: false,
    uptime_secs: 1,
    total_exits: 0,
    restart_backoff: 1,
    last_exit: null,
    fatal_reason: null,
    wait_reason: null,
    cpu_percent: null,
    mem_bytes: null,
    log_rate: { out: { w1: 0, w10: 0, w60: 0, w300: 0 }, err: { w1: 0, w10: 0, w60: 0, w300: 0 } },
    command: 'x',
    args: [],
    work_dir: '',
    ...overrides,
  }
}

describe('app label helpers', () => {
  it('falls back to the app id when no display name is declared', () => {
    const p = program({ app_name: null, description: null })
    expect(appLabel(p)).toBe('shop-web')
    expect(appSecondary(p)).toBeNull()
    expect(appQualified(p)).toBe('shop-web')
    expect(appTitle(p)).toBe('shop-web')
  })

  it('prefers the display name and keeps the id as the secondary label', () => {
    const p = program({ app_name: '商城前台', description: '面向顾客的前端' })
    expect(appLabel(p)).toBe('商城前台')
    expect(appSecondary(p)).toBe('shop-web')
    expect(appQualified(p)).toBe('商城前台 (shop-web)')
    expect(appTitle(p)).toBe('商城前台 (shop-web) — 面向顾客的前端')
  })

  it('keeps two apps with the same display name distinguishable by id', () => {
    const a = program({ app: 'a', app_name: '同名' })
    const b = program({ app: 'b', app_name: '同名' })
    expect(appLabel(a)).toBe(appLabel(b))
    expect(appSecondary(a)).toBe('a')
    expect(appSecondary(b)).toBe('b')
    expect(appQualified(a)).not.toBe(appQualified(b))
  })
})
