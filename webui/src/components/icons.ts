/**
 * Inline SVG icon set (lucide-style strokes, currentColor). Kept tiny and
 * dependency-free on purpose: the shell and views need a handful of 16px
 * glyphs and nothing more. All icons are decorative (aria-hidden); the
 * surrounding text or aria-label carries the meaning
 * (webui-visual-system: 图标体系 — 仅图标控件保留可访问名称).
 *
 * The path data is rendered as real SVG children through the `unsafeSVG`
 * directive. It replaced an `innerHTML=` binding, which Lit wrote as a
 * *property*: SVG elements have no `innerHTML` (the property lives on
 * `Element` only for HTML), so every icon rendered as an empty <svg> and the
 * status badge degenerated into a dot plus a word
 * (webui-visual-system: 图标为可见图形节点).
 */

import { html, nothing, type TemplateResult } from 'lit'
import { unsafeSVG } from 'lit/directives/unsafe-svg.js'

const PATHS: Record<string, string> = {
  dashboard:
    '<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>',
  /* App node in the sidebar tree: a panel rather than a bullet. */
  app: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/>',
  sessions: '<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>',
  settings:
    '<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>',
  gateway:
    '<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>',
  about: '<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>',
  shield:
    '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1 1 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>',
  inbox:
    '<polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>',
  message:
    '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
  back: '<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>',
  forward: '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>',
  zap: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
  clock: '<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>',
  alert:
    '<circle cx="12" cy="12" r="10"/><line x1="12" x2="12" y1="8" y2="12"/><line x1="12" x2="12.01" y1="16" y2="16"/>',
  drag:
    '<circle cx="9" cy="6" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="9" cy="18" r="1"/><circle cx="15" cy="6" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="18" r="1"/>',
  add: '<line x1="12" x2="12" y1="5" y2="19"/><line x1="5" x2="19" y1="12" y2="12"/>',
  sun:
    '<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>',

  /* -- Direction chevrons (sidebar toggle, drawer) ---------------------- */
  'chevron-down': '<path d="m6 9 6 6 6-6"/>',
  'chevron-right': '<path d="m9 18 6-6-6-6"/>',
  'chevron-left': '<path d="m15 18-6-6 6-6"/>',
  'chevrons-left': '<path d="m11 17-5-5 5-5"/><path d="m18 17-5-5 5-5"/>',
  'chevrons-right': '<path d="m6 17 5-5-5-5"/><path d="m13 17 5-5-5-5"/>',

  /* -- Row-tail and toolbar glyphs -------------------------------------- */
  check: '<path d="M20 6 9 17l-5-5"/>',
  /* The row-tail trigger: three dots, drawn rather than typed as a glyph. */
  more: '<circle cx="12" cy="12" r="1" fill="currentColor"/><circle cx="19" cy="12" r="1" fill="currentColor"/><circle cx="5" cy="12" r="1" fill="currentColor"/>',
  close: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
  'arrow-up': '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
  'arrow-down': '<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>',
  copy:
    '<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
  download:
    '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>',
  refresh: '<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/>',
  follow: '<path d="M12 17V3"/><path d="m6 11 6 6 6-6"/><path d="M19 21H5"/>',
  /* Gap marker in the log viewer: skip-forward. */
  skip: '<polygon points="5 4 15 12 5 20 5 4"/><line x1="19" x2="19" y1="5" y2="19"/>',

  /* -- Lifecycle verbs (action menu) ------------------------------------ */
  play: '<polygon points="6 3 20 12 6 21 6 3"/>',
  restart:
    '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
  stop: '<rect width="14" height="14" x="5" y="5" rx="1.5" fill="currentColor" stroke="none"/>',
  /* Declared custom actions: a cog, neutral — never a lifecycle hue. */
  cog: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>',

  /* Lifecycle shapes: each slug gets a *different silhouette* so the status
   * badge still reads in greyscale (webui-visual-system: 状态的颜色与形状分工).
   * Rendered at 12px by the badge's fixed icon slot. */
  'status-running': '<polygon points="6 3 20 12 6 21 6 3"/>',
  'status-starting':
    '<line x1="12" y1="2" x2="12" y2="6"/><line x1="12" y1="18" x2="12" y2="22"/><line x1="4.93" y1="4.93" x2="7.76" y2="7.76"/><line x1="16.24" y1="16.24" x2="19.07" y2="19.07"/><line x1="2" y1="12" x2="6" y2="12"/><line x1="18" y1="12" x2="22" y2="12"/><line x1="4.93" y1="19.07" x2="7.76" y2="16.24"/><line x1="16.24" y1="7.76" x2="19.07" y2="4.93"/>',
  'status-stopping': '<rect width="14" height="14" x="5" y="5" rx="1.5"/>',
  'status-backoff':
    '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
  'status-exited':
    '<rect width="14" height="14" x="5" y="5" rx="1.5" fill="currentColor" stroke="none"/>',
  'status-stopped':
    '<polygon points="7.86 2 16.14 2 22 7.86 22 16.14 16.14 22 7.86 22 2 16.14 2 7.86 7.86 2"/>',
  'status-fatal': '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
}

/** Every icon name the console may render (tests scan this). */
export const ICON_NAMES: readonly string[] = Object.keys(PATHS)

/** Size of the badge icon slot; the badge CSS fixes the same 12px box. */
export const STATUS_ICON_PX = 12

const STATUS_ICON_NAMES: Record<string, string> = {
  running: 'status-running',
  starting: 'status-starting',
  stopping: 'status-stopping',
  backoff: 'status-backoff',
  exited: 'status-exited',
  stopped: 'status-stopped',
  fatal: 'status-fatal',
}

/** Render a decorative inline-SVG icon by name; `nothing` when unknown. */
export function icon(name: string, size = 16): TemplateResult | typeof nothing {
  const body = PATHS[name]
  if (!body) return nothing
  return html`<svg
    aria-hidden="true"
    width=${size}
    height=${size}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.8"
    stroke-linecap="round"
    stroke-linejoin="round"
  >${unsafeSVG(body)}</svg>`
}

/**
 * Imperative variant for code paths that build rows by hand (the log viewer
 * never assigns innerHTML to log content), so those surfaces use the same
 * path data instead of a character glyph. `null` for an unknown name.
 */
export function createIcon(name: string, size = 16): SVGElement | null {
  const body = PATHS[name]
  if (!body) return null
  const tpl = document.createElement('template')
  tpl.innerHTML = `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`
  return tpl.content.firstElementChild as SVGElement | null
}

/**
 * The 12px lifecycle icon for a status slug, or `nothing` for a slug outside
 * the known vocabulary. Decorative: the badge's word carries the meaning.
 */
export function statusIcon(slug: string): TemplateResult | typeof nothing {
  const name = STATUS_ICON_NAMES[slug]
  return name ? icon(name, STATUS_ICON_PX) : nothing
}
