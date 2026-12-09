/**
 * The one place console HTTP requests are made.
 *
 * Everything that used to call `fetch('/api/...')` directly goes through
 * [`apiFetch`], so the 401 → credential → replay flow exists once instead of
 * once per call site (store.ts had two, program-detail.ts a third).
 */

import { withSession } from './credentials.js'
import type { ConsoleMode } from './types.js'

/** An API answer that is not 2xx, carrying the server's own message. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message)
    this.name = 'ApiError'
  }
}

/**
 * `fetch` with the console credential flow applied. Returns the raw response
 * so streaming callers keep it; use {@link apiJson} for JSON endpoints.
 */
export function apiFetch(path: string, init: RequestInit = {}): Promise<Response> {
  const send = () =>
    fetch(path, {
      ...init,
      // Same-origin by default; stated explicitly so a caller can never widen
      // this to a cross-origin request that would drop the session cookie.
      credentials: 'same-origin',
    })
  return withSession(send)
}

/** `apiFetch` plus JSON decoding and an `ApiError` on non-2xx. */
export async function apiJson<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await apiFetch(path, init)
  const body = (await res.json().catch(() => null)) as T | { error?: string } | null
  if (!res.ok) {
    const msg =
      (body as { error?: string } | null)?.error ?? `HTTP ${res.status}`
    throw new ApiError(res.status, msg)
  }
  return body as T
}

/**
 * Which host serves this console (`GET /api/mode`, add-dev-webui D6).
 *
 * The endpoint is credential-exempt (it sits beside `/api/health`), so this
 * deliberately bypasses {@link apiFetch}: a probe must never raise the token
 * gate. Any failure — non-2xx, network error, malformed or unknown `mode` —
 * resolves to `daemon`, the conservative answer that keeps every entry point
 * visible (spec: 探测失败或未知值按 daemon 处理).
 */
export async function fetchMode(): Promise<ConsoleMode> {
  try {
    const res = await fetch('/api/mode', { credentials: 'same-origin' })
    if (!res.ok) return 'daemon'
    const body = (await res.json().catch(() => null)) as { mode?: unknown } | null
    return body?.mode === 'dev' ? 'dev' : 'daemon'
  } catch {
    return 'daemon'
  }
}

/** POST helper for the JSON endpoints (`/api/apply`, program actions). */
export function apiPostJson<T>(path: string, payload: unknown): Promise<T> {
  return apiJson<T>(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  })
}

/**
 * Remove a whole app: `POST /api/apps/<app>/remove` (guard-remove-until-stopped).
 *
 * The daemon owns the guard — a live program yields a 409 `ApiError` carrying
 * the blocking programs and the stop-first remedy, an unknown app a 404. The
 * console never sends stop+remove and never calls apply afterwards: a 2xx
 * means the removal already took effect.
 */
export function removeApp<T = RemoveAppResult>(app: string): Promise<T> {
  return apiJson<T>(`/api/apps/${encodeURIComponent(app)}/remove`, { method: 'POST' })
}

/**
 * Remove one standalone program: `POST /api/programs/<program>/remove`
 * (add-standalone-programs D6). Only `app_dir/adhoc/` records qualify — an
 * app-internal program is a 400. The daemon owns the same guard as app
 * removal: a live program yields a 409 and nothing is deleted.
 */
export function removeProgram<T = RemoveProgramResult>(program: string): Promise<T> {
  return apiJson<T>(`/api/programs/${encodeURIComponent(program)}/remove`, { method: 'POST' })
}

/** A standalone removal has the same wire shape as an app removal. */
export type RemoveProgramResult = RemoveAppResult

/**
 * The removal result shared with `POST /v1/apps/<app>/remove` and
 * `POST /v1/programs/<name>/remove` (supervisor::RemoveOutcome). Field names
 * are the wire contract.
 */
export interface RemoveAppResult {
  /** App name; for a standalone removal, the record (= program) name. */
  app: string
  /** True when a standalone `adhoc/` record was removed. */
  standalone: boolean
  /** The registration record path that was removed (`app_dir/<app>.toml`). */
  config_path: string
  /** True when a scaffold-generated real file was deleted with it. */
  deleted_file: boolean
  /** Deployment config body kept on disk (link registrations), else null. */
  kept_config: string | null
  /**
   * True when there was no record left to delete (removed by hand): the
   * runtime state was still cleaned up, so the removal is satisfied and no
   * apply is needed.
   */
  already_unregistered: boolean
  /** Programs dropped from the runtime projection. */
  programs: string[]
  /** Always true: the removal is immediate, no apply is needed. */
  applied: boolean
  /** One-line summary rendered by the daemon. */
  result: string
}
