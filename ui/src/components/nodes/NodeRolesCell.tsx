import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Node, SetNodeRolesRequest } from '../../api/types'

/** Editable `runs_server`/`runs_proxy` checkboxes for one node — deliberately
 * only ever rendered from a Topology-scoped surface (`TopologyNodesPanel`,
 * the topology-creation wizard's role step), never the plain Nodes tab: a
 * role is that Topology's decision about the node, not the node's own, and
 * the backend enforces that directly (`409` on a node with no Topology at
 * all — see `api::nodes::set_node_roles`). Every node also always runs
 * nullnet-client, shown as plain text since it's universal, not a choice.
 * Same busy/error/`onChanged` pattern as `AssignNodeTopologyCell`; the
 * backend also enforces "exactly one server + one proxy per topology" and
 * returns its rejection as plain text on `409`, surfaced here as-is. */
export function NodeRolesCell({ node, onChanged }: { node: Node; onChanged: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const setRoles = async (runsServer: boolean, runsProxy: boolean) => {
    setBusy(true)
    setError(null)
    try {
      const body: SetNodeRolesRequest = { runs_server: runsServer, runs_proxy: runsProxy }
      await fetchJson(`${API.nodes}/${node.id}/roles`, {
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
      <div className="flex items-center gap-3 text-slate-200">
        <label className="flex items-center gap-1.5">
          <input
            type="checkbox"
            checked={node.runs_server}
            disabled={busy}
            onChange={(e) => setRoles(e.target.checked, node.runs_proxy)}
          />
          server
        </label>
        <label className="flex items-center gap-1.5">
          <input
            type="checkbox"
            checked={node.runs_proxy}
            disabled={busy}
            onChange={(e) => setRoles(node.runs_server, e.target.checked)}
          />
          proxy
        </label>
        <span className="text-slate-500">+ client</span>
      </div>
      {error && <p className="mt-0.5 text-xs text-bad">{error}</p>}
    </div>
  )
}
