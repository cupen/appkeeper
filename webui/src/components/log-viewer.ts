/**
 * Program log viewer (webui-ui: 日志查看 + 高速日志降级显示).
 *
 * - stdout/stderr switchable; starts at the ring-buffer tail, then follows.
 * - Follow mode keeps the viewport pinned to the newest content; scrolling
 *   up pauses following until the user returns to the bottom.
 * - Bounded buffer (~5000 lines): the oldest rows are evicted; when not
 *   following, the scroll position is compensated so history browsing is
 *   not yanked around.
 * - Backend loss surfaces as explicit "跳过 N 行" marker rows (LOG_GAP
 *   frames) — distinct styling, never mixed into log content.
 * - Rendering is rAF-batched: log floods append DOM at most once per frame
 *   (~10 fps cap), so render cost is decoupled from output rate.
 * - Fixed three-palette colour scheme (webui-visual-system: 日志窗口配色档位):
 *   terminal black (default) / paper white / cream, chosen in the toolbar and
 *   persisted per-browser. The palette lives in component-local variables —
 *   it never joins tokens.css and never flips with the app's `wa-dark` theme.
 * - Manual refresh (webui-ui: 暂停跟随时手动刷新): while following is paused,
 *   the toolbar's refresh control re-fetches the stream's current tail through
 *   the existing subscribe channel (the server replays the tail on a fresh
 *   subscribe), keeping following off and the reading position in place. While
 *   following, the control is inert and issues no request.
 * - Copy / download (webui-ui: 复制为纯文本、下载保留原始字节): both cover the
 *   retained buffer only and the toolbar says so; copy strips ANSI, download
 *   keeps it under `<program>-<stdout|stderr>-<timestamp>.log`.
 * - The line-count note names the effective cap: the daemon's
 *   `log_buffer_lines` when it is the smaller bound (webui-ui: 缓冲上限标注).
 */

import { LitElement, css, html } from 'lit'
import { customElement, property, state } from 'lit/decorators.js'
import { consoleStore, type ConsoleStore, type LogListener } from '../lib/store.js'
import type { LogEntry, StreamId } from '../lib/types.js'
import { LOG_STYLE_CHOICES, loadLogStyle, saveLogStyle, type LogStyle } from '../lib/prefs.js'
import {
  parseAnsi,
  readableForeground,
  stripAnsi,
  type AnsiSegment,
} from '../lib/ansi.js'
import { scrollbarStyles } from '../styles/shared.js'

const MAX_ENTRIES = 5000
const MAX_RENDER_FPS_MS = 100

/**
 * Palette text/background values, mirrored from the component-local --log-*
 * variables below. The viewer needs them in JS to run the contrast fallback
 * (design D2) without reading computed styles on every row.
 */
const LOG_PALETTES: Record<LogStyle, { fg: string; bg: string; err: string }> = {
  black: { fg: '#e6e9ef', bg: '#0f1115', err: '#f47174' },
  white: { fg: '#1f2328', bg: '#ffffff', err: '#b42318' },
  cream: { fg: '#4a4234', bg: '#f2eddf', err: '#a63d40' },
}

interface SpanStyle {
  color?: string
  background?: string
  fontWeight?: string
}

@customElement('ak-log-viewer')
export class AkLogViewer extends LitElement {
  @property() program = ''
  /** Injectable for tests; defaults to the shared singleton. */
  @property({ attribute: false }) store: ConsoleStore = consoleStore

  /**
   * Log palette (terminal black / paper white / cream), reflected to the host
   * as `data-log-palette` — the styles key the three variable groups off it.
   * Persisted per-browser; never follows the app's light/dark theme.
   */
  @property({ attribute: 'data-log-palette', reflect: true })
  palette: LogStyle = loadLogStyle()

  @state() private stream: StreamId = 0
  @state() following = true
  @state() entryCount = 0
  /**
   * The daemon's ring-buffer cap (`daemon.log_buffer_lines`, design D5), `null`
   * while the projection has not arrived. When it is lower than `MAX_ENTRIES`
   * the daemon buffer is the effective bound and `.meta` says so.
   */
  @state() private daemonCap: number | null = null
  private storeUnsub: (() => void) | null = null
  private entries: LogEntry[] = []
  /** Partial line carried between frames (frames split mid-line). */
  private carry: string[] = []
  /** Rows appended/evicted since the last paint. */
  private pending: LogEntry[] = []
  private evicted = 0
  private evictedHeight = 0
  private renderTimer: ReturnType<typeof setTimeout> | null = null
  private lastPaint = 0
  private logListener: LogListener | null = null
  private unsubscribeGap: (() => void) | null = null
  private scroller: HTMLElement | null = null
  /**
   * Manual refresh clears the view, which clamps the scroll offset and fires
   * a scroll event; that event must not be read as "user reached the bottom"
   * (webui-ui: 暂停跟随时手动刷新 — following stays off). Each programmatic
   * scroll below (clearing, then re-anchoring) produces at most one event, so
   * exactly one is swallowed per move.
   */
  private swallowNextScroll = false
  /**
   * Reading position captured before a manual refresh, as a fraction of the
   * scrollable range (`scrollTop / (scrollHeight - clientHeight)`). An
   * absolute offset cannot survive the clear (the browser clamps it to 0), so
   * `paint` re-applies this ratio against the tail's new range. `null` when no
   * restore is pending.
   */
  private pendingScrollRatio: number | null = null
  /** Per-entry parse cache: only newly appended lines are parsed (design D2). */
  private readonly segmentCache = new WeakMap<LogEntry, AnsiSegment[]>()
  /** Current in-buffer search term (design D3: never leaves the client). */
  private query = ''
  /** `<mark>` elements in DOM order, collected after every (re)render. */
  private highlights: HTMLElement[] = []
  /** Index into `matches` of the active jump target, `-1` when none. */
  private activeIndex = -1

  static styles = css`
    /* Inner scrollers share the page's scrollbar look (控件同源). */
    ${scrollbarStyles}
    :host {
      display: flex;
      flex-direction: column;
      /* Fills the host's remaining height (program detail: 日志占满剩余高度);
         260px is the floor before the page itself scrolls. */
      flex: 1 1 auto;
      min-height: 260px;
      min-width: 0;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-lg, 10px);
      overflow: hidden;
      /* Fixed log palette (webui-visual-system: 日志窗口配色档位) — component
         locals, not theme tokens: the scroller never flips with the app's
         wa-dark class. Terminal black is the default档. */
      --log-bg: #0f1115;
      --log-fg: #e6e9ef;
      --log-err: #f47174;
      --log-gap: #ff9457;
      /* Search highlight tints: semi-transparent amber works on all three
         palettes without forcing a foreground colour, so ANSI colours survive
         in a marked run (webui-ui: 搜索高亮与跳转). */
      --log-mark: rgba(242, 193, 78, 0.32);
      --log-mark-active: rgba(242, 193, 78, 0.72);
      background: var(--log-bg);
    }
    :host([data-log-palette='white']) {
      --log-bg: #ffffff;
      --log-fg: #1f2328;
      --log-err: #b42318;
      --log-gap: #b45309;
    }
    :host([data-log-palette='cream']) {
      --log-bg: #f2eddf;
      --log-fg: #4a4234;
      --log-err: #a63d40;
      --log-gap: #8a6d3b;
    }
    /* One baseline for the whole toolbar: the tab group, the follow checkbox
       and the palette select all take the single control height, so their
       text sits on the same line (webui-visual-system: 控件同源 / 工具条控件
       等高对齐). */
    .toolbar {
      display: flex;
      align-items: center;
      gap: var(--ak-space-3);
      padding: var(--ak-space-1) var(--ak-space-2);
      background: var(--ak-surface);
      border-bottom: 1px solid var(--ak-border);
      font-size: var(--ak-fs-sm);
      flex: 0 0 auto;
    }
    .tabs {
      display: inline-flex;
      height: var(--ak-control-h);
      box-sizing: border-box;
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      overflow: hidden;
    }
    .tabs button {
      height: 100%;
      padding: 0 var(--ak-space-3);
      box-sizing: border-box;
      border: none;
      background: transparent;
      color: var(--ak-text-dim);
      font: inherit;
      font-size: var(--ak-fs-sm);
      line-height: 1;
      cursor: pointer;
    }
    .tabs button[aria-pressed='true'] {
      background: var(--ak-accent-soft);
      color: var(--ak-accent-hover);
      font-weight: 600;
    }
    .follow {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-2);
      height: var(--ak-control-h);
      color: var(--ak-text-dim);
      cursor: pointer;
      user-select: none;
      font-size: var(--ak-fs-sm);
    }
    /* Themed checkbox: the platform's default control is a different blue in
       both themes, so it is replaced by an accent-coloured box drawn from the
       same tokens as the rest of the kit (webui-visual-system: 控件同源). The
       tick is an inline SVG so it stays crisp and needs no extra asset. */
    .follow input {
      appearance: none;
      -webkit-appearance: none;
      flex: 0 0 auto;
      margin: 0;
      width: 16px;
      height: 16px;
      box-sizing: border-box;
      border: 1px solid var(--ak-border-strong);
      border-radius: 4px;
      background: var(--ak-surface-2);
      cursor: pointer;
      display: inline-grid;
      place-items: center;
    }
    .follow input:hover {
      border-color: var(--ak-accent);
    }
    .follow input:checked {
      border-color: var(--ak-accent-strong);
      background-color: var(--ak-accent-strong);
      background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 12 12'%3E%3Cpath d='M2 6.4 4.6 9 10 3.2' fill='none' stroke='%23ffffff' stroke-width='1.8' stroke-linecap='round' stroke-linejoin='round'/%3E%3C/svg%3E");
      background-size: 12px 12px;
      background-position: center;
      background-repeat: no-repeat;
    }
    .follow input:focus-visible {
      outline: var(--ak-focus-ring);
      outline-offset: 2px;
    }
    /* Palette switch: the toolbar keeps the surface's own colours — only the
       log scroller below changes with the selected档. */
    .palette {
      display: inline-flex;
      align-items: center;
      gap: var(--ak-space-1);
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      white-space: nowrap;
    }
    .palette select {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-1);
      box-sizing: border-box;
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-size: var(--ak-fs-xs);
      cursor: pointer;
    }
    /* Manual refresh (webui-ui: 暂停跟随时手动刷新) and the copy/download
       pair (webui-ui: 复制 / 下载当前缓冲) share one control look, so the
       toolbar stays on a single baseline. */
    .refresh,
    .copy,
    .download {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-size: var(--ak-fs-xs);
      cursor: pointer;
    }
    .refresh:hover:not(:disabled),
    .copy:hover:not(:disabled),
    .download:hover:not(:disabled) {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .refresh:focus-visible,
    .copy:focus-visible,
    .download:focus-visible {
      outline: var(--ak-focus-ring);
      outline-offset: 2px;
    }
    /* Scope marker: copy/download cover the retained buffer only. */
    .buffer-note {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-xs);
      white-space: nowrap;
    }
    /* In-buffer search (webui-ui: 当前缓冲内的文本搜索). Same control height
       and surface as the other toolbar controls. */
    .search-input {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      width: 168px;
      max-width: 40vw;
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-size: var(--ak-fs-xs);
    }
    .search-input:focus-visible {
      outline: var(--ak-focus-ring);
      outline-offset: 2px;
      border-color: var(--ak-border-strong);
    }
    .search-nav {
      height: var(--ak-control-h);
      padding: 0 var(--ak-space-2);
      box-sizing: border-box;
      background: var(--ak-surface-2);
      color: var(--ak-text);
      border: 1px solid var(--ak-border);
      border-radius: var(--ak-radius-sm, 6px);
      font: inherit;
      font-size: var(--ak-fs-xs);
      cursor: pointer;
    }
    .search-nav:hover:not(:disabled) {
      border-color: var(--ak-border-strong);
      color: var(--ak-text-bright);
    }
    .search-nav:focus-visible {
      outline: var(--ak-focus-ring);
      outline-offset: 2px;
    }
    .search-count {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-xs);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
      min-width: 3.5em;
    }
    .spacer {
      flex: 1;
    }
    .meta {
      color: var(--ak-text-dim);
      font-size: var(--ak-fs-sm);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    .scroller {
      flex: 1;
      overflow-y: auto;
      min-height: 0;
      /* offsetParent for the rows: search jumps read row.offsetTop, which is
         only relative to the scroller's own content when it is positioned. */
      position: relative;
      padding: var(--ak-space-2) var(--ak-space-3);
      font-family: var(--ak-font-mono, monospace);
      font-size: var(--ak-fs-sm);
      line-height: 1.5;
    }
    .row {
      white-space: pre-wrap;
      word-break: break-all;
      color: var(--log-fg);
      min-height: 1.5em;
    }
    .row[data-stream='1'] {
      /* stderr stays in the red family on every palette. */
      color: var(--log-err);
    }
    /* Search highlights: text stays a text node inside the <mark>; only the
       tint changes (webui-ui: 搜索高亮与跳转 — 不得以 innerHTML 承载日志). */
    .row mark {
      background: var(--log-mark);
      color: inherit;
      border-radius: 2px;
    }
    .row mark[data-active] {
      background: var(--log-mark-active);
      outline: 1px solid var(--log-mark-active);
    }
    .gap-row {
      display: flex;
      align-items: center;
      gap: 8px;
      margin: var(--ak-space-1) 0;
      padding: 2px var(--ak-space-2);
      border-left: 3px solid var(--log-gap);
      background: color-mix(in srgb, var(--log-gap) 12%, transparent);
      color: var(--log-gap);
      font-family: var(--ak-font-sans, sans-serif);
      font-size: var(--ak-fs-xs);
      font-weight: 600;
      user-select: none;
    }
  `

  connectedCallback(): void {
    super.connectedCallback()
    this.attachLogRouting()
    // The effective buffer cap rides the daemon projection (design D5).
    this.storeUnsub = this.store.subscribe(() => this.syncDaemonCap())
    this.syncDaemonCap()
  }

  disconnectedCallback(): void {
    this.detachLogRouting()
    this.storeUnsub?.()
    this.storeUnsub = null
    if (this.renderTimer) clearTimeout(this.renderTimer)
    super.disconnectedCallback()
  }

  updated(changed: Map<string, unknown>): void {
    // The scroller exists only after the first render — capture lazily.
    if (!this.scroller) {
      this.scroller = this.renderRoot.querySelector('.scroller')
      this.scroller?.addEventListener('scroll', this.onScroll)
    }
    if (changed.has('program')) {
      // Program switched: drop the old stream's content and resubscribe.
      this.clearContent()
      this.resetSearch()
      this.resubscribe()
      if (this.following) this.scrollToBottom()
    }
    this.schedulePaint(true)
  }

  private attachLogRouting(): void {
    this.detachLogRouting()
    this.logListener = (frame) => {
      if (frame.program !== this.program || frame.stream !== this.stream) return
      this.ingestText(frame.text)
    }
    this.logUnsub = this.store.onLogFrame(this.logListener)
    this.unsubscribeGap = this.store.onGap((program, stream, skipped) => {
      if (program !== this.program || stream !== this.stream) return
      this.pushEntries([{ kind: 'gap', skipped }])
    })
  }

  private logUnsub: (() => void) | null = null

  private detachLogRouting(): void {
    this.logUnsub?.()
    this.logUnsub = null
    this.unsubscribeGap?.()
    this.unsubscribeGap = null
  }

  private resubscribe(): void {
    if (!this.program) return
    // (Re)subscribe for the current program/stream; the server replays the
    // ring tail first, then follows.
    this.store.subscribeLogs(this.program, this.stream)
  }

  /** Mirror `daemon.log_buffer_lines`; missing / malformed values mean "no projection". */
  private syncDaemonCap(): void {
    const raw = this.store.getSnapshot().doc?.daemon?.log_buffer_lines
    const next = typeof raw === 'number' && Number.isInteger(raw) && raw > 0 ? raw : null
    if (next !== this.daemonCap) this.daemonCap = next
  }

  /**
   * Toolbar line-count text (webui-ui: 工具栏的行数说明): the retained line
   * count plus the effective cap — the daemon ring when it is the smaller
   * bound (design D5), the viewer's own `MAX_ENTRIES` otherwise.
   */
  private metaText(): string {
    const cap = this.daemonCap
    const capText =
      cap !== null && cap < MAX_ENTRIES
        ? `生效上限 ${cap} 行（守护缓冲）`
        : `缓冲上限 ${MAX_ENTRIES} 行`
    return `${this.entryCount} 行 · ${capText}`
  }

  private setStream(s: StreamId): void {
    if (this.stream === s) return
    this.store.unsubscribeLogs(this.program, this.stream)
    this.stream = s
    this.clearContent()
    this.resetSearch()
    this.resubscribe()
  }

  /** Drop the retained snapshot: entries, partial carry and painted rows. */
  private clearContent(): void {
    this.entries = []
    this.pending = []
    this.carry = []
    this.evicted = 0
    this.evictedHeight = 0
    this.entryCount = 0
    this.pendingScrollRatio = null
    this.highlights = []
    this.activeIndex = -1
    this.scroller?.querySelectorAll('.row, .gap-row').forEach((n) => n.remove())
    this.updateSearchState()
  }

  /** Clear the search term (program / stream switch) and its highlight. */
  private resetSearch(): void {
    this.query = ''
    const input = this.renderRoot.querySelector<HTMLInputElement>('input.search-input')
    if (input) input.value = ''
    this.highlights = []
    this.activeIndex = -1
    this.updateSearchState()
  }

  /**
   * Manual refresh while following is paused (webui-ui: 暂停跟随时手动刷新).
   * A fresh subscribe makes the server replay the stream's current tail, so
   * the stale snapshot is dropped first (no duplicated rows). Following stays
   * off and the user's reading position is not yanked to the bottom: because
   * clearing collapses the content (the browser clamps `scrollTop` to 0), the
   * position is captured as a ratio of the scrollable range and re-applied to
   * the tail's range once it is painted. A bottom-anchored view stays at the
   * bottom. While following the stream is already live, so the control is
   * inert and issues no request.
   */
  private onRefresh(): void {
    if (this.following || !this.program) return
    const scroller = this.scroller
    const range = scroller ? scroller.scrollHeight - scroller.clientHeight : 0
    const ratio =
      scroller && range > 0
        ? Math.min(1, Math.max(0, scroller.scrollTop / range))
        : null
    this.swallowNextScroll = true
    this.store.unsubscribeLogs(this.program, this.stream)
    // Clears the snapshot (and any stale pending ratio) before re-arming it.
    this.clearContent()
    this.pendingScrollRatio = ratio
    this.resubscribe()
  }

  private ingestText(text: string): void {
    // Import lazily to keep the module graph flat in tests.
    const entries = splitLines(text, this.carry)
    this.pushEntries(entries)
  }

  private pushEntries(entries: LogEntry[]): void {
    if (entries.length === 0) return
    this.pending.push(...entries)
    this.entries.push(...entries)
    // Bound the retained history (webui-ui: 有界缓冲).
    while (this.entries.length > MAX_ENTRIES) {
      const dropped = this.entries.shift()
      this.evicted++
      if (dropped?.kind === 'line') this.evictedHeight += 24 // approx row height
      else this.evictedHeight += 28
    }
    this.entryCount = this.entries.length
    this.schedulePaint()
  }

  /** rAF-ish batching: at most one DOM append per MAX_RENDER_FPS_MS. */
  private schedulePaint(immediate = false): void {
    if (this.renderTimer) return
    const elapsed = performance.now() - this.lastPaint
    const delay = immediate || elapsed >= MAX_RENDER_FPS_MS ? 0 : MAX_RENDER_FPS_MS - elapsed
    this.renderTimer = setTimeout(() => {
      this.renderTimer = null
      this.lastPaint = performance.now()
      this.paint()
    }, delay)
  }

  private paint(): void {
    const scroller = this.scroller
    if (!scroller) return
    const batch = this.pending
    this.pending = []
    if (batch.length === 0) return
    const wasFollowing = this.following
    const atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40
    const frag = document.createDocumentFragment()
    for (const e of batch) frag.appendChild(this.buildRow(e))
    // Compensate scroll when the user is reading history and old rows were
    // evicted (webui-ui: 翻阅时高流量不拉回).
    if (!wasFollowing && this.evicted > 0) {
      scroller.scrollTop -= this.evictedHeight
    }
    this.evicted = 0
    this.evictedHeight = 0
    scroller.appendChild(frag)
    // Cap live DOM rows to the same bound as the entry list.
    const rows = scroller.querySelectorAll('.row, .gap-row')
    const overflow = rows.length - MAX_ENTRIES
    for (let i = 0; i < overflow; i++) rows[i]?.remove()
    // Re-anchor the reading position captured by a manual refresh against the
    // tail's own range (webui-ui: 暂停跟随时手动刷新). The programmatic move
    // fires a scroll event, which must not re-enable following — swallow it.
    const restoreRatio = this.pendingScrollRatio
    if (restoreRatio !== null) {
      this.pendingScrollRatio = null
      const range = scroller.scrollHeight - scroller.clientHeight
      this.swallowNextScroll = true
      scroller.scrollTop = range > 0 ? Math.round(restoreRatio * range) : 0
    }
    // While searching the viewport belongs to the user (webui-ui: 搜索不打断
    // 浏览) — never pull it back to the newest line.
    if (wasFollowing && atBottom && this.query === '') this.scrollToBottom()
    if (this.query !== '') this.refreshMatches()
    this.entryCount = this.entries.length
  }

  /**
   * Build one painted row with controlled DOM: text always goes through
   * `textContent`, colours through `style.*`, never `innerHTML` (design D2).
   */
  private buildRow(e: LogEntry): HTMLElement {
    const row = document.createElement('div')
    if (e.kind === 'gap') {
      row.className = 'gap-row'
      row.textContent = `⏭ 跳过 ${e.skipped.toLocaleString()} 行（输出过快，实时流已截断；文件与缓冲完整）`
      return row
    }
    row.className = 'row'
    row.dataset.stream = String(this.stream)
    for (const seg of this.segmentsFor(e)) {
      this.appendSegment(row, seg)
    }
    return row
  }

  private segmentsFor(e: Extract<LogEntry, { kind: 'line' }>): AnsiSegment[] {
    let segments = this.segmentCache.get(e)
    if (!segments) {
      segments = parseAnsi(e.text)
      this.segmentCache.set(e, segments)
    }
    return segments
  }

  /** Resolve one segment to render style, applying the contrast fallback. */
  private segmentStyle(seg: AnsiSegment): SpanStyle {
    const palette = LOG_PALETTES[this.palette]
    const base = this.stream === 1 ? palette.err : palette.fg
    const background = seg.bg ?? palette.bg
    return {
      color: readableForeground(seg.fg, background, base),
      background: seg.bg,
      fontWeight: seg.bold ? '700' : undefined,
    }
  }

  private appendSegment(parent: HTMLElement, seg: AnsiSegment): void {
    const style = this.segmentStyle(seg)
    const query = this.query
    if (query === '' || seg.text === '') {
      parent.appendChild(this.styledText(seg.text, style, false))
      return
    }
    const haystack = seg.text.toLowerCase()
    const needle = query.toLowerCase()
    let from = 0
    let idx = haystack.indexOf(needle, from)
    if (idx === -1) {
      parent.appendChild(this.styledText(seg.text, style, false))
      return
    }
    while (idx !== -1) {
      if (idx > from) parent.appendChild(this.styledText(seg.text.slice(from, idx), style, false))
      parent.appendChild(
        this.styledText(seg.text.slice(idx, idx + needle.length), style, true),
      )
      from = idx + needle.length
      idx = haystack.indexOf(needle, from)
    }
    if (from < seg.text.length) parent.appendChild(this.styledText(seg.text.slice(from), style, false))
  }

  private styledText(text: string, style: SpanStyle, highlight: boolean): HTMLElement {
    // Matches become <mark>; both carry only a text node. Highlights keep the
    // ANSI background out of the tint so the mark stays readable.
    const el = document.createElement(highlight ? 'mark' : 'span')
    if (style.color) el.style.color = style.color
    if (style.background && !highlight) el.style.backgroundColor = style.background
    if (style.fontWeight) el.style.fontWeight = style.fontWeight
    el.textContent = text
    return el
  }

  /** Re-render every row from `entries` (search term changed, unchanged text). */
  private renderAll(): void {
    const scroller = this.scroller
    if (!scroller) return
    const prevTop = scroller.scrollTop
    this.pending = []
    this.evicted = 0
    this.evictedHeight = 0
    scroller.querySelectorAll('.row, .gap-row').forEach((n) => n.remove())
    const frag = document.createDocumentFragment()
    for (const e of this.entries) frag.appendChild(this.buildRow(e))
    this.swallowNextScroll = true
    scroller.appendChild(frag)
    scroller.scrollTop = prevTop
    this.refreshMatches()
  }

  /** Recollect highlight targets after a paint / full re-render. */
  private refreshMatches(): void {
    const scroller = this.scroller
    this.highlights = scroller ? [...scroller.querySelectorAll<HTMLElement>('mark')] : []
    if (this.activeIndex >= this.highlights.length) this.activeIndex = this.highlights.length - 1
    this.applyActive()
    this.updateSearchState()
  }

  private applyActive(): void {
    this.highlights.forEach((mark, i) => mark.toggleAttribute('data-active', i === this.activeIndex))
  }

  private onSearchInput = (e: Event): void => {
    this.query = (e.target as HTMLInputElement).value
    // Searching is browsing: following yields so incoming lines cannot yank
    // the viewport to the bottom (webui-ui: 搜索不打断浏览).
    if (this.query !== '' && this.following) this.following = false
    this.renderAll()
  }

  private onSearchKeydown = (e: KeyboardEvent): void => {
    if (e.key === 'Enter') {
      e.preventDefault()
      this.jump(e.shiftKey ? -1 : 1)
    } else if (e.key === 'Escape') {
      e.preventDefault()
      this.query = ''
      ;(e.target as HTMLInputElement).value = ''
      this.renderAll()
    }
  }

  /** Cycle to the next (+1) / previous (-1) match, then scroll it into view. */
  private jump(dir: 1 | -1): void {
    const total = this.highlights.length
    if (total === 0) return
    this.activeIndex =
      this.activeIndex < 0
        ? dir > 0
          ? 0
          : total - 1
        : (this.activeIndex + dir + total) % total
    this.applyActive()
    this.scrollToActive()
    this.updateSearchState()
  }

  private scrollToActive(): void {
    const scroller = this.scroller
    const mark = this.highlights[this.activeIndex]
    const row = mark?.closest<HTMLElement>('.row')
    if (!scroller || !row) return
    // Position the target near the top third of the viewport; never at the
    // bottom (webui-ui: 搜索与跳转不把视口拉回底部).
    const margin = Math.max(0, scroller.clientHeight / 3)
    scroller.scrollTop = Math.max(0, row.offsetTop - margin)
  }

  private updateSearchState(): void {
    const count = this.renderRoot.querySelector('.search-count')
    if (!count) return
    const total = this.highlights.length
    if (this.query === '') count.textContent = ''
    else if (total === 0) count.textContent = '无匹配'
    else if (this.activeIndex >= 0) count.textContent = `${this.activeIndex + 1}/${total}`
    else count.textContent = `${total} 处`
  }

  private scrollToBottom(): void {
    const scroller = this.scroller
    if (scroller) scroller.scrollTop = scroller.scrollHeight
  }

  private onScroll = (): void => {
    // Ignore the scroll event produced by a manual refresh clearing the view.
    if (this.swallowNextScroll) {
      this.swallowNextScroll = false
      return
    }
    const scroller = this.scroller
    if (!scroller) return
    const atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40
    // Following yields to browsing (webui-ui: 跟随让位于浏览) and resumes at
    // the bottom.
    if (atBottom !== this.following) {
      this.following = atBottom
    }
  }

  private static readonly PALETTE_LABEL: Record<LogStyle, string> = {
    black: '终端黑',
    white: '纸面白',
    cream: '米黄',
  }

  private onPaletteChange(e: Event): void {
    const value = (e.target as HTMLSelectElement).value as LogStyle
    if (!(LOG_STYLE_CHOICES as readonly string[]).includes(value)) return
    // Takes effect immediately (the styles key off the reflected attribute)
    // and persists for the next visit (webui-ui: 档位切换即时生效且持久).
    this.palette = value
    saveLogStyle(value)
  }

  /** Copy the buffer as plain text (webui-ui: 复制结果 MUST 为纯文本). */
  private onCopy = (): void => {
    void writeClipboard(bufferedPlainText(this.entries))
  }

  /** Download the buffer as raw bytes with ANSI preserved (webui-ui: 下载结果 MUST 为原始字节). */
  private onDownload = (): void => {
    const blob = new Blob([bufferedRawText(this.entries)], {
      type: 'text/plain;charset=utf-8',
    })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = logDownloadName(this.program, this.stream, new Date())
    link.rel = 'noopener'
    document.body.appendChild(link)
    link.click()
    link.remove()
    // Release the blob URL after the download manager has taken it.
    setTimeout(() => URL.revokeObjectURL(url), 0)
  }

  render() {
    return html`
      <div class="toolbar">
        <div class="tabs" role="group" aria-label="输出流">
          <button aria-pressed=${this.stream === 0} @click=${() => this.setStream(0)}>stdout</button>
          <button aria-pressed=${this.stream === 1} @click=${() => this.setStream(1)}>stderr</button>
        </div>
        <label class="follow">
          <input
            type="checkbox"
            .checked=${this.following}
            @change=${(e: Event) => {
              this.following = (e.target as HTMLInputElement).checked
              if (this.following) this.scrollToBottom()
            }}
          />
          跟随
        </label>
        <label class="palette">
          配色
          <select
            class="palette-select"
            aria-label="日志配色档位"
            .value=${this.palette}
            @change=${this.onPaletteChange}
          >
            ${LOG_STYLE_CHOICES.map(
              (style) => html`<option value=${style} ?selected=${style === this.palette}>
                ${AkLogViewer.PALETTE_LABEL[style]}
              </option>`,
            )}
          </select>
        </label>
        <button
          class="refresh"
          type="button"
          title=${this.following ? '跟随中自动更新' : '重新获取最新日志'}
          aria-label="刷新日志"
          @click=${this.onRefresh}
        >
          刷新
        </button>
        <button
          class="copy"
          type="button"
          title="仅复制当前缓冲（纯文本，不含 ANSI 控制序列）"
          aria-label="复制当前缓冲为纯文本"
          @click=${this.onCopy}
        >
          复制
        </button>
        <button
          class="download"
          type="button"
          title="仅下载当前缓冲（原始字节，保留 ANSI 控制序列）"
          aria-label="下载当前缓冲为原始字节"
          @click=${this.onDownload}
        >
          下载
        </button>
        <span class="buffer-note">仅当前缓冲</span>
        <input
          class="search-input"
          type="search"
          placeholder="搜索缓冲"
          aria-label="搜索日志缓冲"
          .value=${this.query}
          @input=${this.onSearchInput}
          @keydown=${this.onSearchKeydown}
        />
        <button
          class="search-nav prev"
          type="button"
          title="上一处"
          aria-label="上一处匹配"
          @click=${() => this.jump(-1)}
        >
          ↑
        </button>
        <button
          class="search-nav next"
          type="button"
          title="下一处"
          aria-label="下一处匹配"
          @click=${() => this.jump(1)}
        >
          ↓
        </button>
        <span class="search-count" aria-live="polite"></span>
        <span class="spacer"></span>
        <span class="meta">${this.metaText()}</span>
      </div>
      <div
        class="scroller"
        role="log"
        aria-label=${`${this.program} ${this.stream === 0 ? 'stdout' : 'stderr'} 日志`}
        aria-live=${this.following ? 'polite' : 'off'}
      ></div>
    `
  }
}

/** Real log lines in the retained buffer (gap markers carry no source text). */
function bufferedLines(entries: LogEntry[]): string[] {
  return entries.flatMap((e) => (e.kind === 'line' ? [e.text] : []))
}

/** Clipboard text for the current buffer: plain lines, ANSI stripped (design D4). */
export function bufferedPlainText(entries: LogEntry[]): string {
  return bufferedLines(entries).map(stripAnsi).join('\n')
}

/** Download text for the current buffer: raw lines, ANSI preserved (design D4). */
export function bufferedRawText(entries: LogEntry[]): string {
  const lines = bufferedLines(entries)
  return lines.length === 0 ? '' : `${lines.join('\n')}\n`
}

/** Download filename `<program>-<stdout|stderr>-<YYYYMMDD-HHmmss>.log` (design D4). */
export function logDownloadName(program: string, stream: StreamId, at: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  const stamp =
    `${at.getFullYear()}${pad(at.getMonth() + 1)}${pad(at.getDate())}` +
    `-${pad(at.getHours())}${pad(at.getMinutes())}${pad(at.getSeconds())}`
  const name = program.replace(/[^\w.-]+/g, '_') || 'program'
  return `${name}-${stream === 0 ? 'stdout' : 'stderr'}-${stamp}.log`
}

/**
 * Clipboard write with a legacy fallback: the async Clipboard API exists only
 * in secure contexts (localhost counts), while the console may be reached over
 * plain HTTP on a LAN address.
 */
async function writeClipboard(text: string): Promise<void> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
      return
    }
  } catch {
    // Fall through to the selection-based copy.
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.style.position = 'fixed'
  area.style.top = '-1000px'
  document.body.appendChild(area)
  area.select()
  try {
    document.execCommand('copy')
  } catch {
    // Nothing else to try; the user can still select the text by hand.
  } finally {
    area.remove()
  }
}

/** Split frame text into line entries, carrying a trailing partial line. */
export function splitLines(text: string, carry: string[]): LogEntry[] {
  const entries: LogEntry[] = []
  let rest = text
  if (carry.length > 0) {
    rest = carry.pop()! + text
  }
  let start = 0
  for (let i = 0; i < rest.length; i++) {
    if (rest.charCodeAt(i) === 10) {
      entries.push({ kind: 'line', text: rest.slice(start, i) })
      start = i + 1
    }
  }
  if (start < rest.length) {
    carry.push(rest.slice(start))
  }
  return entries
}

declare global {
  interface HTMLElementTagNameMap {
    'ak-log-viewer': AkLogViewer
  }
}
