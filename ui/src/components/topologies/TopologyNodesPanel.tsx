import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { AssignNodeRequest, Backend, Node, Topology } from '../../api/types'
import { NodeRolesCell } from '../nodes/NodeRolesCell'
import { NodeStatusCell } from '../nodes/NodeStatusCell'

/** The Nodes block on `TopologyDetailPage` — assign/remove nodes, edit
 * roles in place (`NodeRolesCell`), and see status, from the Topology's
 * own page instead of hunting for it in the Nodes table. The backend
 * enforces "exactly one server + one proxy per topology" and returns its
 * rejection as plain text on `409`. */
export function TopologyNodesPanel({
  topology,
  nodes,
  backends,
  onChanged,
}: {
  topology: Topology
  nodes: Node[]
  backends: Backend[]
  onChanged: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const assigned = nodes.filter((n) => n.topology_id === topology.id)
  const unassigned = nodes.filter((n) => n.topology_id === null)
  const backendName = (id: string) => backends.find((b) => b.id === id)?.name ?? id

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

  return (
    <div>
      {assigned.length === 0 ? (
        <p className="text-sm text-slate-500">— no nodes assigned yet —</p>
      ) : (
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead className="text-xs text-slate-500">
              <tr>
                <th className="border-b border-slate-800 pb-2 pr-4 font-medium">node</th>
                <th className="border-b border-slate-800 pb-2 pr-4 font-medium">backend</th>
                <th className="border-b border-slate-800 pb-2 pr-4 font-medium">roles</th>
                <th className="border-b border-slate-800 pb-2 pr-4 font-medium">IP</th>
                <th className="border-b border-slate-800 pb-2 pr-4 font-medium">status</th>
                <th className="border-b border-slate-800 pb-2 font-medium"></th>
              </tr>
            </thead>
            <tbody>
              {assigned.map((n) => (
                <tr key={n.id} className="border-b border-slate-900 last:border-0">
                  <td className="py-2 pr-4">{n.name}</td>
                  <td className="py-2 pr-4 text-slate-400">{backendName(n.backend_id)}</td>
                  <td className="py-2 pr-4">
                    <NodeRolesCell node={n} onChanged={onChanged} />
                  </td>
                  <td className="py-2 pr-4 font-mono text-xs text-slate-400">
                    {n.ip ?? <span className="text-slate-600">—</span>}
                  </td>
                  <td className="py-2 pr-4">
                    <NodeStatusCell node={n} />
                  </td>
                  <td className="py-2">
                    <button
                      onClick={() => patch(n.id, { topology_id: null })}
                      disabled={busy}
                      className="text-xs text-bad hover:brightness-110 disabled:opacity-50"
                      title="remove from this topology"
                    >
                      remove
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {unassigned.length > 0 && (
        <div className="mt-3 flex items-center gap-2">
          <select
            value=""
            disabled={busy}
            onChange={(e) => patch(e.target.value, { topology_id: topology.id })}
            className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
          >
            <option value="">+ add node…</option>
            {unassigned.map((n) => (
              <option key={n.id} value={n.id}>
                {n.name} ({backendName(n.backend_id)})
              </option>
            ))}
          </select>
        </div>
      )}
      {error && <p className="mt-1.5 text-xs text-bad">{error}</p>}
    </div>
  )
}
