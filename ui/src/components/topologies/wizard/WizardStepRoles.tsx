import { useState } from 'react'
import { API, fetchJson } from '../../../api/client'
import type { Node, SetNodeRolesRequest } from '../../../api/types'

type RoleValue = 'none' | 'server' | 'proxy' | 'both'

function roleValue(n: Node): RoleValue {
  if (n.runs_server && n.runs_proxy) return 'both'
  if (n.runs_server) return 'server'
  if (n.runs_proxy) return 'proxy'
  return 'none'
}

const ROLE_LABELS: Record<RoleValue, string> = {
  none: 'plain node (client only)',
  server: 'server + client',
  proxy: 'proxy + client',
  both: 'server + proxy + client',
}

/** Step 3: assign each selected node's role — the same underlying
 * `PATCH /api/nodes/{id}/roles` `NodeRolesCell` uses elsewhere, just as one
 * role picker instead of two independent checkboxes. Clearer here, where
 * picking among the four actual *combinations* (plain/server/proxy/both) is
 * the real decision for a fresh assignment, rather than two flags edited
 * independently after the fact.
 *
 * nullnet is single-server/single-proxy (see `deploy::validate_topology`),
 * so `onNext` stays disabled until exactly one node here is a server and
 * exactly one is a proxy — may be the same node. The backend enforces this
 * invariant too (`api::nodes::conflicting_role`), surfaced here as a plain
 * `409` if two role picks ever race each other. */
export function WizardStepRoles({
  nodes,
  reloadNodes,
  onNext,
}: {
  nodes: Node[]
  reloadNodes: () => void
  onNext: () => void
}) {
  const [busyId, setBusyId] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  const serverCount = nodes.filter((n) => n.runs_server).length
  const proxyCount = nodes.filter((n) => n.runs_proxy).length
  const canProceed = serverCount === 1 && proxyCount === 1

  const setRole = async (node: Node, value: RoleValue) => {
    setBusyId(node.id)
    setError(null)
    try {
      const body: SetNodeRolesRequest = {
        runs_server: value === 'server' || value === 'both',
        runs_proxy: value === 'proxy' || value === 'both',
      }
      await fetchJson(`${API.nodes}/${node.id}/roles`, {
        method: 'PATCH',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      reloadNodes()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusyId(null)
    }
  }

  return (
    <div className="space-y-4">
      <p className="text-sm text-slate-400">
        Pick each node's role. nullnet needs exactly one server and one proxy — the same node can hold
        both. Every node always also runs the nullnet client.
      </p>

      <div className="overflow-hidden rounded-lg border border-slate-800">
        {nodes.map((n) => (
          <div
            key={n.id}
            className="flex items-center gap-3 border-b border-slate-800 px-3 py-2 text-sm last:border-0"
          >
            <span className="flex-1">{n.name}</span>
            <select
              value={roleValue(n)}
              disabled={busyId === n.id}
              onChange={(e) => setRole(n, e.target.value as RoleValue)}
              className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
            >
              {(Object.keys(ROLE_LABELS) as RoleValue[]).map((v) => (
                <option key={v} value={v}>
                  {ROLE_LABELS[v]}
                </option>
              ))}
            </select>
          </div>
        ))}
      </div>

      <p className={`text-sm ${canProceed ? 'text-good' : 'text-warn'}`}>
        server: {serverCount}/1{serverCount === 1 ? ' ✓' : ''} · proxy: {proxyCount}/1
        {proxyCount === 1 ? ' ✓' : ''}
      </p>
      {error && <p className="text-sm text-bad">{error}</p>}

      <div className="flex items-center gap-3 pt-1">
        <button
          onClick={onNext}
          disabled={!canProceed}
          className="rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          next: build & deploy →
        </button>
      </div>
    </div>
  )
}
