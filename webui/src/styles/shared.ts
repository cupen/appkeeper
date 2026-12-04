/**
 * Shared view style kit. Every routed view composes `viewStyles` with its
 * own `css` fragment so panels, tables, empty states, skeletons, callouts
 * and key/value rows look identical everywhere. These live inside each
 * component's shadow root, so the focus-visible rules here cover anchors
 * and focusable elements that the document-level rule cannot reach.
 */

import { css } from 'lit'

/**
 * Page scrollbar styling, shared by every component that owns an inner
 * scroller. Document-level rules cannot reach shadow roots, so a log block,
 * a table container or an output tail would otherwise fall back to the
 * platform scrollbar — the shell and the content would look like two
 * different apps (webui-visual-system: 控件同源).
 */
export const scrollbarStyles = css`
  :host,
  * {
    scrollbar-width: thin;
    scrollbar-color: var(--ak-border-strong) transparent;
  }
  *::-webkit-scrollbar {
    width: 10px;
    height: 10px;
  }
  *::-webkit-scrollbar-thumb {
    background: var(--ak-border-strong);
    border-radius: var(--ak-radius-full);
    border: 2px solid transparent;
    background-clip: content-box;
  }
  *::-webkit-scrollbar-track {
    background: transparent;
  }
`

export const viewStyles = css`
  :host {
    display: block;
  }

  /* --ak---ak- Page header --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-- */
  .page-head {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: var(--ak-space-4);
    flex-wrap: wrap;
    margin-bottom: var(--ak-space-5);
  }
  .page-title {
    margin: 0;
    font-size: var(--ak-fs-2xl);
    font-weight: 650;
    letter-spacing: -0.015em;
    color: var(--ak-text-bright);
  }
  .page-sub {
    margin: var(--ak-space-1) 0 0;
    color: var(--ak-text-dim);
    font-size: var(--ak-fs-md);
  }

  /* --ak---ak- Panels --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-- */
  .panel {
    background: var(--ak-surface);
    border: 1px solid var(--ak-border);
    border-radius: var(--ak-radius-lg);
    box-shadow: var(--ak-shadow-1);
    overflow: hidden;
  }
  /* 8.1: at narrow widths a wide child (e.g. a data table) must stay
     reachable — clip only vertically, let the user swipe horizontally. */
  @media (max-width: 640px) {
    .panel {
      overflow-x: auto;
    }
  }
  .panel-pad {
    padding: var(--ak-space-4);
  }
  .panel-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--ak-space-3);
    flex-wrap: wrap;
    padding: var(--ak-space-3) var(--ak-space-4);
    border-bottom: 1px solid var(--ak-border);
  }
  .panel-title {
    margin: 0;
    font-size: var(--ak-fs-lg);
    font-weight: 600;
    color: var(--ak-text-bright);
  }
  .panel-caption {
    /* Explanatory text: never below the sm step, never the weakest colour
       (webui-visual-system: 文字对比度与标签语言). */
    color: var(--ak-text-dim);
    font-size: var(--ak-fs-sm);
  }

  /* --ak---ak- Tables --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-- */
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    text-align: left;
    padding: var(--ak-space-3) var(--ak-space-4);
    border-bottom: 1px solid var(--ak-border);
    vertical-align: middle;
  }
  th {
    color: var(--ak-text-dim);
    font-weight: 600;
    /* Table headers are explanatory text: never below the sm step, never
       upper-cased or letter-spaced (webui-visual-system: 文字对比度与标签语言). */
    font-size: var(--ak-fs-sm);
    background: var(--ak-surface-2);
    white-space: nowrap;
  }
  tbody tr {
    transition: background var(--ak-dur) var(--ak-ease);
  }
  tbody tr:hover {
    background: var(--ak-surface-2);
  }
  tbody tr:last-child td {
    border-bottom: none;
  }
  /* Only a fatal row keeps a leading-edge marker; every other state is told
     by its badge alone and row backgrounds stay uniform
     (webui-visual-system: 状态的颜色与形状分工). */
  tbody tr[data-status='fatal'] td:first-child {
    box-shadow: inset 2px 0 0 0 var(--ak-status-failed);
  }

  /* --ak---ak- Typography helpers --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  .mono {
    font-family: var(--ak-font-mono);
    font-size: var(--ak-fs-sm);
  }
  .tnum {
    font-variant-numeric: tabular-nums;
  }
  .dim {
    color: var(--ak-text-dim);
  }

  /* --ak---ak- Links --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  a {
    color: var(--ak-accent);
    text-decoration: none;
    transition: color var(--ak-dur) var(--ak-ease);
  }
  a:hover {
    color: var(--ak-accent-hover);
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  a:focus-visible {
    outline: var(--ak-focus-ring);
    outline-offset: 2px;
    border-radius: var(--ak-radius-sm);
  }
  button:focus-visible,
  textarea:focus-visible,
  input:focus-visible,
  select:focus-visible,
  [tabindex]:focus-visible {
    outline: var(--ak-focus-ring);
    outline-offset: 2px;
  }

  /* --ak---ak- Empty states --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  .empty {
    padding: var(--ak-space-10) var(--ak-space-6);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--ak-space-2);
    text-align: center;
    color: var(--ak-text-dim);
  }
  .empty .glyph {
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border-radius: var(--ak-radius-full);
    background: var(--ak-surface-2);
    border: 1px solid var(--ak-border);
    color: var(--ak-text-dim);
    margin-bottom: var(--ak-space-2);
  }
  .empty .title {
    color: var(--ak-text-bright);
    font-weight: 600;
    font-size: var(--ak-fs-lg);
  }
  .empty .hint {
    margin: 0;
    font-size: var(--ak-fs-sm);
    max-width: 42ch;
  }
  .empty .cta {
    margin-top: var(--ak-space-3);
  }

  /* --ak---ak- Loading skeletons --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak-- */
  .skel {
    border-radius: var(--ak-radius-sm);
    background: linear-gradient(
      90deg,
      var(--ak-surface-2) 25%,
      var(--ak-surface-3) 45%,
      var(--ak-surface-2) 65%
    );
    background-size: 200% 100%;
    animation: appkeeper-shimmer 1.4s ease-in-out infinite;
  }
  .skel-row {
    display: flex;
    gap: var(--ak-space-4);
    padding: var(--ak-space-4);
    border-bottom: 1px solid var(--ak-border);
  }
  .skel-row:last-child {
    border-bottom: none;
  }
  .skel-line {
    height: 12px;
  }
  @keyframes appkeeper-shimmer {
    from {
      background-position: 180% 0;
    }
    to {
      background-position: -80% 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .skel {
      animation: none;
    }
  }

  /* --ak---ak- Callouts --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  .callout {
    display: flex;
    align-items: flex-start;
    gap: var(--ak-space-2);
    padding: var(--ak-space-3) var(--ak-space-4);
    border-radius: var(--ak-radius-md);
    border: 1px solid;
    font-size: var(--ak-fs-md);
    margin: 0 0 var(--ak-space-4);
  }
  .callout svg {
    flex: 0 0 auto;
    margin-top: 2px;
  }
  /* Callouts carry their tone in the border only: a saturated fill behind
     explanatory text lowers contrast and competes with the status badges
     (webui-visual-system: 状态的颜色与形状分工 / App 概况汇总提示条降噪). */
  .callout-error {
    color: var(--ak-text);
    background: var(--ak-surface);
    border-color: var(--ak-status-failed-border);
  }
  .callout-warn,
  .callout-warning {
    color: var(--ak-text);
    background: var(--ak-surface);
    border-color: var(--ak-status-working-border);
  }
  .callout-info {
    color: var(--ak-text);
    background: var(--ak-surface);
    border-color: var(--ak-status-done-border);
  }

  /* --ak---ak- Chips --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 10px;
    border-radius: var(--ak-radius-full);
    border: 1px solid var(--ak-border);
    background: var(--ak-surface-2);
    color: var(--ak-text-dim);
    font-size: var(--ak-fs-xs);
    white-space: nowrap;
  }
  .chip .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--ak-text-faint);
  }
  .chip b {
    color: var(--ak-text-bright);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  /* --ak---ak- Key/value rows --ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak---ak- */
  .kv {
    display: grid;
    grid-template-columns: minmax(140px, 220px) 1fr;
    gap: var(--ak-space-2) var(--ak-space-6);
    padding: var(--ak-space-3) 0;
    border-bottom: 1px solid var(--ak-border);
    margin: 0;
  }
  .kv:last-child {
    border-bottom: none;
  }
  .kv dt {
    color: var(--ak-text-dim);
    font-size: var(--ak-fs-md);
  }
  .kv dd {
    margin: 0;
    color: var(--ak-text);
    font-variant-numeric: tabular-nums;
    overflow-wrap: anywhere;
  }
`
