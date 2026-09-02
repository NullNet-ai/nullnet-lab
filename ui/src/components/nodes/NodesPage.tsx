import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Backend, CreateNodeRequest, Node, Topology } from '../../api/types'
import { Block } from '../layout/Block'
import { Card } from '../layout/Card'
import { PageHeader } from '../layout/PageHeader'
import { AddNodeForm } from './AddNodeForm'
import { AssignNodeTopologyCell } from './AssignNodeTopologyCell'
import { DeleteNodeButton } from './DeleteNodeButton'
import { NodePowerButtons } from './NodePowerButtons'
import { NodeStatusCell } from './NodeStatusCell'

/** Plain, read-only summary of a node's current role — editing one lives
 * only on its Topology's own page (`TopologyNodesPanel`'s `NodeRolesCell`)
 * or the topology-creation wizard, never here: a role is that Topology's
 * decision about the node, not the node's own to hand-edit from its pooled
 * listing. */
function roleSummary(n: Node): string {
  if (n.runs_server && n.runs_proxy) return 'server + proxy'
  if (n.runs_server) return 'server'
  if (n.runs_proxy) return 'proxy'
  return n.topology_id ? 'client only' : '—'
}

/** Nodes grouped by the backend they're pooled on, instead of one flat
 * table — a node's backend is what actually limits which Topology it can
 * practically join, so that grouping carries real information. */
export function NodesPage({
  nodes,
  nodesError,
  nodesLoading,
  reloadNodes,
  topologies,
  backends,
  onOpen,
}: {
  nodes: Node[] | null
  nodesError: string | null
  nodesLoading: boolean
  reloadNodes: () => void
  topologies: Topology[]
  backends: Backend[]
  /** Opens this node's `NodeDetailPage` (live container list) — see `App`. */
  onOpen: (nodeId: string) => void
}) {
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

  const save = async (fields: { topologyId: string; backendId: string; name: string }) => {
    setSaving(true)
    setSaveError(null)
    try {
      const body: CreateNodeRequest = {
        backend_id: fields.backendId,
        name: fields.name,
        ...(fields.topologyId ? { topology_id: fields.topologyId } : {}),
      }
      await fetchJson(API.nodes, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      setAdding(false)
      reloadNodes()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  const byBackend = new Map<string, Node[]>()
  for (const n of nodes ?? []) {
    const list = byBackend.get(n.backend_id) ?? []
    list.push(n)
    byBackend.set(n.backend_id, list)
  }

  return (
    <div>
      <PageHeader
        title="Nodes"
        subtitle="Pooled per backend. Assign to a topology from here — its role is that topology's own decision, set from its page."
        action={
          !adding && (
            <button
              onClick={() => setAdding(true)}
              className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105"
            >
              + Add node
            </button>
          )
        }
      />

      {adding && (
        <div className="mb-4">
          <Card>
            <AddNodeForm
              topologies={topologies}
              backends={backends}
              saving={saving}
              error={saveError}
              onCancel={() => setAdding(false)}
              onSave={save}
            />
          </Card>
        </div>
      )}

      {nodesLoading && <p className="text-slate-500">loading…</p>}
      {nodesError && <p className="text-bad">{nodesError}</p>}
      {!nodesLoading && !nodesError && nodes && (
        nodes.length === 0 ? (
          <p className="text-slate-500">no nodes yet</p>
        ) : (
          backends
            .filter((b) => byBackend.has(b.id))
            .map((b) => (
              <Block key={b.id} title={b.name}>
                <div className="overflow-x-auto">
                  <table className="w-full text-left text-sm">
                    <thead className="text-xs text-slate-500">
                      <tr>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">node</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">roles</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">topology</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">IP</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">status</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium">power</th>
                        <th className="border-b border-slate-800 pb-2 pr-4 font-medium"></th>
                        <th className="border-b border-slate-800 pb-2 font-medium"></th>
                      </tr>
                    </thead>
                    <tbody>
                      {(byBackend.get(b.id) ?? []).map((n) => (
                        <tr key={n.id} className="border-b border-slate-900 last:border-0">
                          <td className="py-2 pr-4">{n.name}</td>
                          <td className="py-2 pr-4 text-slate-400">{roleSummary(n)}</td>
                          <td className="py-2 pr-4">
                            <AssignNodeTopologyCell node={n} topologies={topologies} onChanged={reloadNodes} />
                          </td>
                          <td className="py-2 pr-4 font-mono text-xs text-slate-400">
                            {n.ip ?? <span className="text-slate-600">—</span>}
                          </td>
                          <td className="py-2 pr-4">
                            <NodeStatusCell node={n} />
                          </td>
                          <td className="py-2 pr-4">
                            <NodePowerButtons node={n} onChanged={reloadNodes} />
                          </td>
                          <td className="py-2 pr-4">
                            <button
                              onClick={() => onOpen(n.id)}
                              className="text-xs text-slate-400 underline decoration-slate-600 underline-offset-2 hover:text-slate-200"
                            >
                              containers →
                            </button>
                          </td>
                          <td className="py-2">
                            <DeleteNodeButton nodeId={n.id} onDeleted={reloadNodes} />
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Block>
            ))
        )
      )}
    </div>
  )
}
