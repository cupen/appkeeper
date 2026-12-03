/**
 * App label helpers (app-id-name-desc D9). The display name (`app_name`) is
 * presentation only: routing, selection and every action keep addressing the
 * app id (`app`). All surfaces that name an app go through these helpers so a
 * display name never forks the navigation model.
 */

import type { ProgramInfo } from './types.js'

export type AppLabelled = Pick<ProgramInfo, 'app' | 'app_name' | 'description'>

/** Primary label: the declared display name, else the app id. */
export function appLabel(p: AppLabelled): string {
  return p.app_name ?? p.app
}

/** Weak secondary label: the app id, only when a display name is declared. */
export function appSecondary(p: AppLabelled): string | null {
  return p.app_name ? p.app : null
}

/** `显示名 (app id)`, or the bare app id when no display name is declared. */
export function appQualified(p: AppLabelled): string {
  return appSecondary(p) ? `${appLabel(p)} (${p.app})` : appLabel(p)
}

/** Hover/accessible title: the qualified label plus `desc` when declared. */
export function appTitle(p: AppLabelled): string {
  return p.description ? `${appQualified(p)} — ${p.description}` : appQualified(p)
}
