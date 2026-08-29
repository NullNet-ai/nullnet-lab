import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { AssignNodeRequest, Topology, Node } from '../../api/types'

/** An always-editable `<select>` of Topologies (plus "— unassigned —") for one
 * node row — Phase 5 only let `topology_id` be set at node-creation time; this
 * is Phase 6's way to assign/reassign/unassign a node afterward, e.g. to
 * fix up a topology that's missing a role. Same busy/error/`onChanged`
 * pattern as `NodePowerButtons`. */
export function AssignNodeTopologyCell({
  node,
  topologies,
  onChanged,
}: {
  node: Node
  topologies: Topology[]
  onChanged: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const assign = async (topologyId: string) => {
    setBusy(true)
    setError(null)
    try {
      const body: AssignNodeRequest = { topology_id: topologyId || null }
      await fetchJson(`${API.nodes}/${node.id}/topology`, {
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
      <select
        value={node.topology_id ?? ''}
        disabled={busy}
        onChange={(e) => assign(e.target.value)}
        className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
      >
        <option value="">— unassigned —</option>
        {topologies.map((topology) => (
          <option key={topology.id} value={topology.id}>
            {topology.name}
          </option>
        ))}
      </select>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
