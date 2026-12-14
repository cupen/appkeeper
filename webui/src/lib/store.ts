/**
 * Console store: merges WS snapshots/deltas into one StatusDoc, owns the
 * transport lifecycle (WS preferred, periodic polling as fallback), and
 * exposes log subscriptions to viewers. Framework-agnostic — Lit
 * components bind through `consoleController`.
 *
 * Transport rules (webui-ui: 状态实时刷新 + 后端不可达降级):
 * - WS open   → live (snapshot then deltas, server-side cadence),
 * - WS down   → poll `/api/overview` at the user's refresh interval and flag
 *               the doc as polled so the UI can show a degraded banner,
 * - WS back   → stop polling; the fresh snapshot clears staleness.
 */

import {
  ApiError,
  apiFetch,
  apiJson,
  fetchMode,
  removeApp,
  removeProgram,
  type RemoveAppResult,
  type RemoveProgramResult,
} from './api.js'
import { bootstrap } from './bootstrap.js'
import { loadRefreshMs, saveRefreshMs, type RefreshMs } from './prefs.js'
import {
  HISTORY_POINTS,
  type ConsoleMode,
  type MetricsHistoryDoc,
  type PendingDoc,
  type ProgramInfo,
  type ProgramSeries,
  type StatusDoc,
  type StreamId,
  type SystemSeries,
} from './types.js'
import { WsClient, type WsState } from './ws-client.js'
import type { ReactiveController, ReactiveControllerHost } from 'lit'

export type Transport = 'connecting' | 'live' | 'poll' | 'offline'

export interface ConsoleSnapshot {
  doc: StatusDoc | null
  transport: Transport
  /** Which host serves this console; `daemon` until `/api/mode` says otherwise. */
  mode: ConsoleMode
}

/** `ok` / non-zero exit (`failed`) / killed by the timeout (`timeout`) /
 * the request itself failed (`error` — unknown program or action, network
 * error, daemon did not answer). */
export type ActionOutcomeStatus = 'ok' | 'failed' | 'timeout' | 'error'

/**
 * One finished custom action (webui-ui: 自定义动作入口与结果反馈). Rendered by
 * the global result panel, so it survives navigation until the user closes
 * it. `error` is the failure reason when no result body was produced.
 */
export interface ActionOutcome {
  /** Monotonic id; the panel dismisses by it. */
  readonly id: number
  readonly program: string
  readonly action: string
  readonly status: ActionOutcomeStatus
  readonly exitCode: number | null
  readonly durationMs: number
  /** Output tail, at most 4000 bytes (server contract). */
  readonly output: string
  /** Failure reason for `error` outcomes; `null` otherwise. */
  readonly error: string | null
}

/** Wire shape of `POST /api/programs/{name}/actions/{action}`. */
export interface ActionResultBody {
  program: string
  action: string
  exit_code: number | null
  duration_ms: number
  timed_out: boolean
  output: string
}

function actionKey(program: string, action: string): string {
  return `${program}\u0000${action}`
}

/** An empty series (before the first frame for that program). */
function emptySeries(name: string): ProgramSeries {
  return { name, ts: [], cpu: [], mem: [], log_ts: [], out: [], err: [] }
}

/** Keep only the newest `HISTORY_POINTS` points (the window is bounded). */
function trimSeries(s: ProgramSeries): ProgramSeries {
  const cut = Math.max(0, s.ts.length - HISTORY_POINTS)
  const logCut = Math.max(0, s.log_ts.length - HISTORY_POINTS)
  return {
    name: s.name,
    ts: s.ts.slice(cut),
    cpu: s.cpu.slice(cut),
    mem: s.mem.slice(cut),
    log_ts: s.log_ts.slice(logCut),
    out: s.out.slice(logCut),
    err: s.err.slice(logCut),
  }
}

/** A HISTORY frame replaces the whole window (design D6). */
function normalizeHistory(doc: MetricsHistoryDoc): MetricsHistoryDoc {
  const cut = Math.max(0, doc.system.ts.length - HISTORY_POINTS)
  return {
    seq: doc.seq,
    step_ms: doc.step_ms,
    system: {
      ts: doc.system.ts.slice(cut),
      cpu: doc.system.cpu.slice(cut),
      mem_used: doc.system.mem_used.slice(cut),
      mem_total: doc.system.mem_total.slice(cut),
    },
    programs: [...doc.programs]
      .map(trimSeries)
      .sort((a, b) => a.name.localeCompare(b.name)),
  }
}

/**
 * Append a SAMPLE frame's points. Points are keyed by timestamp: a point at or
 * before the last cached one is a racing tick, not new data (the server's
 * incremental window can overlap by one tick).
 */
function appendSeries(current: ProgramSeries | undefined, incoming: ProgramSeries): ProgramSeries {
  const base = current ?? emptySeries(incoming.name)
  const lastTs = base.ts[base.ts.length - 1]
  const lastLogTs = base.log_ts[base.log_ts.length - 1]
  const ts: number[] = []
  const cpu: (number | null)[] = []
  const mem: (number | null)[] = []
  const logTs: number[] = []
  const out: (number | null)[] = []
  const err: (number | null)[] = []
  for (let i = 0; i < incoming.ts.length; i++) {
    const t = incoming.ts[i]!
    if (lastTs !== undefined && t <= lastTs) continue
    ts.push(t)
    cpu.push(incoming.cpu[i] ?? null)
    mem.push(incoming.mem[i] ?? null)
  }
  for (let i = 0; i < incoming.log_ts.length; i++) {
    const t = incoming.log_ts[i]!
    if (lastLogTs !== undefined && t <= lastLogTs) continue
    logTs.push(t)
    out.push(incoming.out[i] ?? null)
    err.push(incoming.err[i] ?? null)
  }
  return trimSeries({
    name: base.name || incoming.name,
    ts: [...base.ts, ...ts],
    cpu: [...base.cpu, ...cpu],
    mem: [...base.mem, ...mem],
    log_ts: [...base.log_ts, ...logTs],
    out: [...base.out, ...out],
    err: [...base.err, ...err],
  })
}

/** Append a SAMPLE frame to the cached window (system series included). */
function appendSystem(current: SystemSeries, incoming: SystemSeries): SystemSeries {
  const last = current.ts[current.ts.length - 1]
  const ts: number[] = []
  const cpu: (number | null)[] = []
  const memUsed: number[] = []
  const memTotal: number[] = []
  for (let i = 0; i < incoming.ts.length; i++) {
    const t = incoming.ts[i]!
    if (last !== undefined && t <= last) continue
    ts.push(t)
    cpu.push(incoming.cpu[i] ?? null)
    memUsed.push(incoming.mem_used[i] ?? 0)
    memTotal.push(incoming.mem_total[i] ?? 0)
  }
  const merged: SystemSeries = {
    ts: [...current.ts, ...ts],
    cpu: [...current.cpu, ...cpu],
    mem_used: [...current.mem_used, ...memUsed],
    mem_total: [...current.mem_total, ...memTotal],
  }
  const cut = Math.max(0, merged.ts.length - HISTORY_POINTS)
  return {
    ts: merged.ts.slice(cut),
    cpu: merged.cpu.slice(cut),
    mem_used: merged.mem_used.slice(cut),
    mem_total: merged.mem_total.slice(cut),
  }
}

function appendHistory(
  current: MetricsHistoryDoc | null,
  incoming: MetricsHistoryDoc,
): MetricsHistoryDoc {
  if (!current) return normalizeHistory(incoming)
  const byName = new Map(current.programs.map((s) => [s.name, s]))
  for (const s of incoming.programs) byName.set(s.name, appendSeries(byName.get(s.name), s))
  return {
    seq: incoming.seq,
    step_ms: incoming.step_ms,
    system: appendSystem(current.system, incoming.system),
    programs: [...byName.values()].sort((a, b) => a.name.localeCompare(b.name)),
  }
}

export type LogListener = (frame: { program: string; stream: StreamId; text: string }) => void

function wsUrl(): string {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${proto}//${location.host}/ws`
}

export class ConsoleStore {
  private doc: StatusDoc | null = null
  /**
   * The retained metrics window (design D6). Deliberately outside `doc`: the
   * status projection is shared with `/v1` and must not grow history fields.
   * A HISTORY frame replaces it, a SAMPLE frame appends one point per series.
   */
  private metricsDoc: MetricsHistoryDoc | null = null
  private transport: Transport = 'connecting'
  /** `daemon` until `/api/mode` proves otherwise (spec: 未知/失败按 daemon). */
  private mode: ConsoleMode = 'daemon'
  private modeProbed = false
  private listeners = new Set<() => void>()
  private client: WsClient | null = null
  private pollTimer: ReturnType<typeof setInterval> | null = null
  private logListeners = new Set<LogListener>()
  private gapListeners = new Set<(program: string, stream: StreamId, skipped: number) => void>()
  private refreshMs: RefreshMs = loadRefreshMs()
  private logFrames: { program: string; stream: StreamId; text: string }[] = []
  private flushScheduled = false
  private flashNotice: { ok: boolean; text: string } | null = null
  /** Apps removed since the last snapshot (STATUS `apps_gone`). */
  private removedApps = new Set<string>()
  /** Finished custom actions, oldest first (global result panel). */
  private actionOutcomeList: ActionOutcome[] = []
  /** `${program}\u0000${action}` keys currently running (busy state). */
  private runningActions = new Set<string>()
  private nextActionId = 1
  /** One-line 409 notice; a rejected duplicate never opens a result card. */
  private actionHintText: string | null = null

  /** Log subscriptions survive reconnects: WS resubscribes on snapshot. */
  private subscriptions = new Set<string>() // `${program}\u0000${stream}`

  start(): void {
    if (this.client) return
    // Probe the host once per session, independently of the transport: the
    // console must know whether it is the `ak dev` host before it can
    // converge its entry points (add-dev-webui 7.1).
    void this.probeMode()
    this.client = new WsClient(wsUrl(), {
      snapshot: (doc) => {
        this.removedApps.clear()
        this.doc = {
          daemon: doc.daemon,
          programs: [...doc.programs].sort(byAppThenName),
          pending: doc.pending ?? emptyPending(),
        }
        this.setTransport('live')
        this.stopPolling()
        // A fresh connection resets log routing; re-subscribe viewers.
        for (const key of this.subscriptions) {
          const idx = key.indexOf('\u0000')
          this.client?.subscribe(key.slice(0, idx), Number(key[idx + 1]) as 0 | 1)
        }
        this.emit()
      },
      delta: (programs, pending, removed, appsGone) => {
        if (!this.doc) return
        this.mergeDelta(programs, removed)
        this.dropMetrics(removed)
        if (appsGone?.length) {
          // A removed app record is authoritative even when it declared no
          // programs (nothing to drop from the projection) — remember it so
          // the views can converge and navigate away.
          for (const a of appsGone) this.removedApps.add(a)
        }
        if (pending !== undefined) this.doc = { ...this.doc, pending }
        this.emit()
      },
      log: (program, stream, text) => {
        this.logFrames.push({ program, stream, text })
        this.flushLogFrames()
      },
      gap: (program, stream, skipped) => {
        for (const g of this.gapListeners) g(program, stream, skipped)
      },
      metrics: (doc, mode) => {
        // Points always enter the ring — display throttling only shapes the
        // render cadence, never the history granularity (design D6).
        this.metricsDoc = mode === 'replace' ? normalizeHistory(doc) : appendHistory(this.metricsDoc, doc)
        this.emit()
      },
      error: () => {
        /* frame-level errors surface as logs; nothing actionable */
      },
      handshakeRefused: () => {
        // Distinguish "needs a credential" from "backend down" with one
        // REST probe: only a 401 here raises the gate (apiFetch owns the
        // prompt + replay). Any other failure is the offline path the
        // transport banner already covers.
        void apiFetch('/api/overview')
          .then((res) => {
            if (res.status === 401 && this.client) this.client.connect()
          })
          .catch(() => {
            /* offline: stateChange already flipped the transport banner */
          })
      },
      stateChange: (state: WsState) => {
        if (state === 'open') return // snapshot handler flips to live
        if (state === 'closed') {
          this.setTransport(this.doc ? 'poll' : 'offline')
          this.startPolling()
        }
      },
    })
    this.client.connect()
  }

  stop(): void {
    this.client?.close()
    this.client = null
    this.stopPolling()
  }

  // --ak- reactive glue --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => this.listeners.delete(listener)
  }

  getSnapshot(): ConsoleSnapshot {
    return { doc: this.doc, transport: this.transport, mode: this.mode }
  }

  /** The serving host; `daemon` until the `/api/mode` probe resolves. */
  get consoleMode(): ConsoleMode {
    return this.mode
  }

  /** The retained metrics window (`null` before the first history frame). */
  get metrics(): MetricsHistoryDoc | null {
    return this.metricsDoc
  }

  /** One program's metrics series, or `null` when no history covers it. */
  metricsFor(program: string): ProgramSeries | null {
    return this.metricsDoc?.programs.find((s) => s.name === program) ?? null
  }

  /**
   * One-shot host probe (`GET /api/mode`). Runs once per store; a failure or
   * unknown value resolves to `daemon` inside {@link fetchMode}, so the UI
   * can never hide an entry point because the probe hiccuped.
   */
  private async probeMode(): Promise<void> {
    if (this.modeProbed) return
    this.modeProbed = true
    this.mode = await fetchMode()
    this.emit()
  }

  get refreshInterval(): RefreshMs {
    return this.refreshMs
  }

  setRefreshInterval(ms: RefreshMs): void {
    this.refreshMs = ms
    saveRefreshMs(ms)
    // Polling cadence follows the preference; WS cadence is server-side.
    if (this.pollTimer) {
      this.stopPolling()
      this.startPolling()
    }
    this.emit()
  }

  // --ak- apply --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak--

  /** The current pending projection (never null; empty when in sync). */
  get pending(): PendingDoc {
    return this.doc?.pending ?? emptyPending()
  }

  /**
   * A one-shot console notice that survives navigation (e.g. "app removed; no
   * apply needed" after the overview falls back to the dashboard). Rendered by
   * the overview bar until dismissed.
   */
  get flash(): { ok: boolean; text: string } | null {
    return this.flashNotice
  }

  setFlash(text: string, ok = true): void {
    this.flashNotice = { ok, text }
    this.emit()
  }

  clearFlash(): void {
    if (!this.flashNotice) return
    this.flashNotice = null
    this.emit()
  }

  /**
   * Whether [`app`] was removed since the last snapshot (STATUS `apps_gone`).
   * The shell uses it to leave a page whose app no longer exists, including
   * one that declared no programs at all.
   */
  wasAppRemoved(app: string): boolean {
    return this.removedApps.has(app)
  }

  /**
   * Apply pending changes via the control-plane API. Scope mirrors the CLI:
   * app + optional program restrict the blast radius; restart also restarts
   * unchanged programs (user-stopped ones stay stopped — server semantics).
   * Returns the rendered result text (or throws with the API error).
   */
  async apply(opts: { app?: string; program?: string; restart?: boolean } = {}): Promise<string> {
    const body: Record<string, unknown> = { restart: opts.restart ?? false }
    if (opts.app) body['app'] = opts.app
    if (opts.program) body['program'] = opts.program
    const v = await apiJson<{ result?: string; error?: string }>('/api/apply', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    })
    // The WS delta / next poll refreshes state; nudge immediately for UI
    // snappiness by re-polling the overview once.
    void this.pollOnceIfNotLive()
    return v?.result ?? 'applied'
  }

  private async pollOnceIfNotLive(): Promise<void> {
    if (this.transport === 'live' && this.client) return
    await this.pollOnce()
  }

  /**
   * Run one lifecycle action on a program (`start` / `stop` / `restart`) via
   * the control plane. The daemon owns the semantics; a non-2xx answer throws
   * an `ApiError` carrying its message so inline row actions can show it
   * (webui-ui: 快捷操作失败有反馈). Degraded (polling) sessions refresh once
   * so the row state converges without waiting for the next tick.
   */
  async programAction(
    program: string,
    action: 'start' | 'stop' | 'restart',
  ): Promise<string> {
    const v = await apiJson<{ result?: string }>(
      `/api/programs/${encodeURIComponent(program)}/${action}`,
      { method: 'POST' },
    )
    void this.pollOnceIfNotLive()
    return v?.result ?? `${action} 已提交`
  }

  /**
   * Run one declared custom action (webui-api: Web 自定义动作端点). The
   * request waits synchronously on the daemon for the action to finish or
   * time out — no client timeout is set, matching the server's bound of the
   * action timeout plus 15s (design D4).
   *
   * While it runs, `(program, action)` is in the running set so the menu item
   * and the detail-page button can show busy and refuse a second trigger; the
   * rest of the page stays interactive. A finished action is appended to the
   * global result list (success / failed / timeout), a 409 (same action
   * already running) only raises a one-line hint, and any other failure is
   * recorded with its reason rather than swallowed (design D4).
   *
   * Returns the recorded outcome, or `null` when the request was refused
   * (duplicate / 409) and therefore never enters the panel.
   */
  async runAction(program: string, action: string): Promise<ActionOutcome | null> {
    const key = actionKey(program, action)
    if (this.runningActions.has(key)) {
      this.actionHintText = `动作 ${program}.${action} 已在运行，未重复执行`
      this.emit()
      return null
    }
    this.runningActions.add(key)
    this.actionHintText = null
    this.emit()
    try {
      const body = await apiJson<ActionResultBody>(
        `/api/programs/${encodeURIComponent(program)}/actions/${encodeURIComponent(action)}`,
        { method: 'POST' },
      )
      const outcome: ActionOutcome = {
        id: this.nextActionId++,
        program,
        action,
        status: body.timed_out ? 'timeout' : body.exit_code === 0 ? 'ok' : 'failed',
        exitCode: body.exit_code ?? null,
        durationMs: body.duration_ms,
        output: body.output ?? '',
        error: null,
      }
      this.actionOutcomeList = [...this.actionOutcomeList, outcome]
      return outcome
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        // Mutual exclusion, no queueing: one line, no result card.
        this.actionHintText = `动作 ${program}.${action} 已在运行，未重复执行`
        return null
      }
      const outcome: ActionOutcome = {
        id: this.nextActionId++,
        program,
        action,
        status: 'error',
        exitCode: null,
        durationMs: 0,
        output: '',
        error: e instanceof Error ? e.message : String(e),
      }
      this.actionOutcomeList = [...this.actionOutcomeList, outcome]
      return outcome
    } finally {
      this.runningActions.delete(key)
      this.emit()
      void this.pollOnceIfNotLive()
    }
  }

  /** Custom-action outcomes, oldest first (global result panel). */
  get actionOutcomes(): readonly ActionOutcome[] {
    return this.actionOutcomeList
  }

  /** The one-line 409 notice, if any. */
  get actionHint(): string | null {
    return this.actionHintText
  }

  /** True while `(program, action)` is running (busy / no re-trigger). */
  isActionRunning(program: string, action: string): boolean {
    return this.runningActions.has(actionKey(program, action))
  }

  /**
   * Snapshot of the actions currently running (design D4): the result panel
   * shows one line per entry so a run stays visible after the overlay closes.
   */
  get runningActionList(): readonly { program: string; action: string }[] {
    return [...this.runningActions].map((key) => {
      const sep = key.indexOf('\u0000')
      return { program: key.slice(0, sep), action: key.slice(sep + 1) }
    })
  }

  dismissActionOutcome(id: number): void {
    const next = this.actionOutcomeList.filter((o) => o.id !== id)
    if (next.length === this.actionOutcomeList.length) return
    this.actionOutcomeList = next
    this.emit()
  }

  dismissActionHint(): void {
    if (this.actionHintText === null) return
    this.actionHintText = null
    this.emit()
  }

  /** Test/reset seam: drop every recorded outcome and the hint. */
  clearActionOutcomes(): void {
    if (this.actionOutcomeList.length === 0 && this.actionHintText === null) return
    this.actionOutcomeList = []
    this.actionHintText = null
    this.emit()
  }

  /**
   * Remove one whole app through the Web endpoint
   * (guard-remove-until-stopped). The daemon owns the guard and the result;
   * this never stops anything and never applies afterwards. A 409/404 throws
   * an `ApiError` carrying the daemon's message, and the caller keeps the
   * page as-is.
   *
   * Live WS sessions receive the removal as a STATUS delta with `removed`;
   * degraded (polling) sessions are refreshed here so the removed app cannot
   * linger.
   */
  async removeApp(app: string): Promise<RemoveAppResult> {
    const result = await removeApp(app)
    // The server already dropped the record and these programs; apply the
    // same removal locally so the sidebar/overview converge immediately even
    // before the next WS delta (a 2xx answer is authoritative).
    this.removedApps.add(app)
    if (result.programs?.length) {
      this.mergeDelta([], result.programs)
    }
    this.emit()
    await this.pollOnceIfNotLive()
    return result
  }

  /**
   * Remove one standalone program through the Web endpoint
   * (add-standalone-programs D6). The daemon owns the guard — a live program
   * yields a 409 `ApiError` and nothing is deleted, an app-internal program a
   * 400. A 2xx answer is authoritative, so its dropped program is applied
   * locally before the next WS delta; degraded sessions refresh once.
   */
  async removeProgram(program: string): Promise<RemoveProgramResult> {
    const result = await removeProgram(program)
    if (result.programs?.length) {
      this.mergeDelta([], result.programs)
    }
    this.emit()
    await this.pollOnceIfNotLive()
    return result
  }

  // --ak- log subscriptions --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-

  subscribeLogs(program: string, stream: StreamId): void {
    const key = `${program}\u0000${stream}`
    this.subscriptions.add(key)
    this.client?.subscribe(program, stream)
  }

  unsubscribeLogs(program: string, stream: StreamId): void {
    const key = `${program}\u0000${stream}`
    this.subscriptions.delete(key)
    this.client?.unsubscribe(program, stream)
  }

  onLogFrame(l: LogListener): () => void {
    this.logListeners.add(l)
    return () => this.logListeners.delete(l)
  }

  onGap(l: (program: string, stream: StreamId, skipped: number) => void): () => void {
    this.gapListeners.add(l)
    return () => this.gapListeners.delete(l)
  }

  /** Batch frames per microtask so viewers append in render-sized lumps. */
  private flushLogFrames(): void {
    if (this.flushScheduled) return
    this.flushScheduled = true
    queueMicrotask(() => {
      this.flushScheduled = false
      for (const f of this.logFrames) {
        for (const l of this.logListeners) l(f)
      }
      this.logFrames = []
    })
  }

  // --ak- internals --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak--

  /**
   * Merge one STATUS delta. `removed` carries program names the server dropped
   * (a whole app was removed); they must be deleted from the projection — an
   * additive merge would leave stale, still-clickable rows behind
   * (guard-remove-until-stopped 4.3).
   */
  private mergeDelta(programs: ProgramInfo[], removed?: string[]): void {
    if (!this.doc) return
    const byName = new Map(this.doc.programs.map((p) => [p.name, p]))
    for (const name of removed ?? []) byName.delete(name)
    for (const p of programs) byName.set(p.name, p)
    this.doc = {
      daemon: this.doc.daemon,
      programs: [...byName.values()].sort(byAppThenName),
      pending: this.doc.pending,
    }
  }

  /** Drop series of removed programs (the projection drops the rows). */
  private dropMetrics(removed: string[] | undefined): void {
    if (!this.metricsDoc || !removed?.length) return
    const gone = new Set(removed)
    const kept = this.metricsDoc.programs.filter((s) => !gone.has(s.name))
    if (kept.length === this.metricsDoc.programs.length) return
    this.metricsDoc = { ...this.metricsDoc, programs: kept }
  }

  /**
   * Degraded transport: no WS frames arrive, so refetch the whole history per
   * poll tick (design D5 — loopback plus gzip is enough). A malformed answer
   * (a stubbed non-history endpoint) is ignored rather than cached.
   */
  private async refreshMetrics(): Promise<void> {
    try {
      const doc = await apiJson<MetricsHistoryDoc>('/api/metrics/history')
      if (!doc || typeof doc.seq !== 'number' || !doc.system || !Array.isArray(doc.programs)) {
        return
      }
      this.metricsDoc = normalizeHistory(doc)
      this.emit()
    } catch {
      /* the transport banner already reports the outage */
    }
  }

  private async pollOnce(): Promise<void> {
    try {
      const res = await apiFetch('/api/overview')
      if (!res.ok) throw new Error(`HTTP ${res.status}`)
      const doc = (await res.json()) as StatusDoc
      // A poll returns a whole document, so it supersedes the incremental
      // removal bookkeeping (absent apps are simply absent).
      this.removedApps.clear()
      this.doc = {
        daemon: doc.daemon,
        programs: [...doc.programs].sort(byAppThenName),
        pending: doc.pending ?? emptyPending(),
      }
      // Polling succeeded → the backend is reachable (degraded but alive).
      if (this.transport !== 'live') this.setTransport('poll')
      this.emit()
      // No WS frames arrive while degraded, so the history is refetched per
      // tick (design D5). Only a reachable backend is asked.
      void this.refreshMetrics()
    } catch {
      this.setTransport('offline')
      this.emit()
    }
  }

  private startPolling(): void {
    if (this.pollTimer) return
    void this.pollOnce()
    this.pollTimer = setInterval(() => void this.pollOnce(), this.refreshMs)
  }

  private stopPolling(): void {
    if (this.pollTimer) clearInterval(this.pollTimer)
    this.pollTimer = null
  }

  private setTransport(t: Transport): void {
    if (this.transport === t) return
    this.transport = t
    this.emit()
  }

  private emit(): void {
    for (const l of this.listeners) l()
  }
}

function byAppThenName(a: ProgramInfo, b: ProgramInfo): number {
  return (a.app + '\u0000' + a.name).localeCompare(b.app + '\u0000' + b.name)
}

function emptyPending(): PendingDoc {
  return { programs: [], apps_added: [], apps_removed: [], daemon_hints: [], errors: [] }
}

/** Lit reactive controller: bind a component to the console store. */
export class ConsoleController implements ReactiveController {
  private unsubscribe: (() => void) | null = null

  constructor(
    private host: ReactiveControllerHost,
    private store: ConsoleStore,
  ) {
    host.addController(this)
  }

  get snapshot(): ConsoleSnapshot {
    return this.store.getSnapshot()
  }

  hostConnected(): void {
    // add-webui-launch-command 6.4: a `?token=` launch URL must finish its
    // cookie exchange before the first console request; otherwise the initial
    // /api/overview would 401 and raise the gate even though the token is
    // valid. `bootstrap()` is idempotent and resolves immediately when no
    // token is present.
    void bootstrap()
      .catch(() => {
        /* a failed bootstrap falls through to the normal 401 gate */
      })
      .finally(() => this.store.start())
    this.unsubscribe = this.store.subscribe(() => this.host.requestUpdate())
    this.host.requestUpdate()
  }

  hostDisconnected(): void {
    this.unsubscribe?.()
    this.unsubscribe = null
  }
}

/** Shared singleton for the app shell + views. */
export const consoleStore = new ConsoleStore()
