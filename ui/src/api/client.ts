// Centralizes every backend route this app calls — one place to update if
// src/api/mod.rs's paths ever change, instead of string literals scattered
// across components.
export const API = {
  builderConfig: '/api/builder-config',
  capability: '/api/capability',
  backends: '/api/backends',
  topologies: '/api/topologies',
  builds: '/api/builds',
  nodes: '/api/nodes',
} as const

/**
 * Fetches `url` and parses it as JSON, throwing the response body as the
 * error message on a non-2xx status — callers see the backend's real
 * rejection text (e.g. "this machine does not meet the 'local' builder's
 * minimum requirements: ...") instead of a bare status code.
 */
export async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init)
  if (!res.ok) throw new Error(await res.text())
  return res.json() as Promise<T>
}
