// Centralizes every backend route this app calls — one place to update if
// src/api/mod.rs's paths ever change, instead of string literals scattered
// across components.
export const API = {
  builderConfig: '/api/builder-config',
  capability: '/api/capability',
  backends: '/api/backends',
  topologies: '/api/topologies',
  builds: '/api/builds',
  gitRefs: '/api/git-refs',
  nodes: '/api/nodes',
  checkReachability: '/api/nodes/check-reachability',
  stacks: '/api/stacks',
} as const

/**
 * Fetches `url` and parses it as JSON, throwing the response body as the
 * error message on a non-2xx status — callers see the backend's real
 * rejection text (e.g. "this machine does not meet the 'local' builder's
 * minimum requirements: ...") instead of a bare status code.
 *
 * Several write endpoints (e.g. `POST /api/builder-config`) succeed with a
 * bare `204 No Content` — no body to parse. `res.json()` on an empty body
 * throws "Unexpected end of JSON input", so treat 204/empty responses as
 * `undefined` instead of parsing them; callers that expect a body keep
 * getting one.
 */
export async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init)
  if (!res.ok) throw new Error(await res.text())
  if (res.status === 204) return undefined as T
  const text = await res.text()
  return (text ? JSON.parse(text) : undefined) as T
}
