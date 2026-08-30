import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { AssignNodeRequest, Node, Topology } from '../../api/types'

/** Assign/remove nodes for one Topology, from the Topology's own row —
 * `AssignNodeTopologyCell` already covers this per-node from `NodesSection`;
 * this is the same `PATCH /api/nodes/{id}/topology` from the other
 * direction, so a Topology doesn't only gain/lose nodes one dropdown away
 * in a different table. The backend enforces "exactly one server + one
 * proxy per topology" and returns its rejection as plain text on `409`. */
export function TopologyNodesCell({
  topology,
  nodes,
  onChanged,
}: {
  topology: Topology
  nodes: Node[]
  onChanged: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const assigned = nodes.filter((n) => n.topology_id === topology.id)
  const unassigned = nodes.filter((n) => n.topology_id === null)

  const patch = async (nodeId: string, body: AssignNodeRequest) => {
    setBusy(true)
    setError(null)
    try {
      await fetchJson(`${API.nodes}/${nodeId}/topology`, {
        method: 'PATCH',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  const roleTag = (n: Node) =>
    [n.runs_server && 'server', n.runs_proxy && 'proxy'].filter(Boolean).join('/')

  return (
    <div className="space-y-1">
      {assigned.length === 0 && <p className="text-slate-600">— no nodes —</p>}
      {assigned.map((n) => (
        <div key={n.id} className="flex items-center gap-1.5">
          <span>
            {n.name}
            {roleTag(n) && <span className="text-slate-500"> ({roleTag(n)})</span>}
          </span>
          <button
            onClick={() => patch(n.id, { topology_id: null })}
            disabled={busy}
            className="text-xs text-red-400 hover:text-red-300 disabled:opacity-50"
            title="remove from this topology"
          >
            ×
          </button>
        </div>
      ))}
      {unassigned.length > 0 && (
        <select
          value=""
          disabled={busy}
          onChange={(e) => patch(e.target.value, { topology_id: topology.id })}
          className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-xs text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
        >
          <option value="">+ add node…</option>
          {unassigned.map((n) => (
            <option key={n.id} value={n.id}>
              {n.name}
            </option>
          ))}
        </select>
      )}
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
