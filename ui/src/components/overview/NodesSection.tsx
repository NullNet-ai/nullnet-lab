import { useEffect, useRef, useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Backend, CreateNodeRequest, Topology, Node } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { AddNodeForm } from '../nodes/AddNodeForm'
import { AssignNodeTopologyCell } from '../nodes/AssignNodeTopologyCell'
import { DeleteNodeButton } from '../nodes/DeleteNodeButton'
import { NodePowerButtons } from '../nodes/NodePowerButtons'
import { NodeStatusCell } from '../nodes/NodeStatusCell'
import { Card } from '../layout/Card'
import { Section } from '../layout/Section'
import { formatTimestamp } from '../../lib/format'
import { ResourceTable } from './ResourceTable'

const ACTIVE_STATUSES = new Set(['preparing'])

/** Every node always runs nullnet-client too — that's universal, not a
 * choice, so it's shown unconditionally rather than stored per-node. */
function rolesLabel(n: Node): string {
  const roles = ['client']
  if (n.runs_server) roles.push('server')
  if (n.runs_proxy) roles.push('proxy')
  return roles.join(', ')
}

export function NodesSection() {
  const { data, error, loading, reload } = useFetch<Node[]>(API.nodes)
  const { data: topologies } = useFetch<Topology[]>(API.topologies)
  const { data: backends } = useFetch<Backend[]>(API.backends)
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const intervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  // Nodes provision in the background (see api::nodes::spawn_node_job) —
  // while any row is still preparing, poll the whole list every few
  // seconds so its status/log/IP update live, same as
  // `GoldenTemplateStatusCell` does per-backend. Unlike that cell, this
  // needs no dedicated endpoint: `list_nodes` already returns everything a
  // row needs to render.
  useEffect(() => {
    const anyActive = (data ?? []).some((n) => ACTIVE_STATUSES.has(n.status))
    if (anyActive && intervalRef.current === null) {
      intervalRef.current = setInterval(reload, 3000)
    } else if (!anyActive && intervalRef.current !== null) {
      clearInterval(intervalRef.current)
      intervalRef.current = null
    }
    return () => {
      if (intervalRef.current !== null) {
        clearInterval(intervalRef.current)
        intervalRef.current = null
      }
    }
  }, [data, reload])

  const save = async (fields: {
    topologyId: string
    backendId: string
    name: string
    runsServer: boolean
    runsProxy: boolean
  }) => {
    setSaving(true)
    setSaveError(null)
    try {
      const body: CreateNodeRequest = {
        backend_id: fields.backendId,
        name: fields.name,
        runs_server: fields.runsServer,
        runs_proxy: fields.runsProxy,
        ...(fields.topologyId ? { topology_id: fields.topologyId } : {}),
      }
      await fetchJson(API.nodes, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      setAdding(false)
      reload()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  const backendName = (id: string) => backends?.find((b) => b.id === id)?.name ?? id

  return (
    <div className="space-y-4">
      <Card>
        {adding ? (
          <AddNodeForm
            topologies={topologies ?? []}
            backends={backends ?? []}
            saving={saving}
            error={saveError}
            onCancel={() => setAdding(false)}
            onSave={save}
          />
        ) : (
          <button
            onClick={() => setAdding(true)}
            className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500"
          >
            + add node
          </button>
        )}
      </Card>

      <Section title="Nodes" data={data} error={error} loading={loading} emptyMessage="no nodes yet">
        {(nodes) => (
          <ResourceTable
            rows={nodes}
            rowKey={(n) => n.id}
            columns={[
              { header: 'name', render: (n) => n.name },
              { header: 'backend', render: (n) => backendName(n.backend_id) },
              {
                header: 'topology',
                render: (n) => (
                  <AssignNodeTopologyCell node={n} topologies={topologies ?? []} onChanged={reload} />
                ),
              },
              { header: 'roles', render: (n) => rolesLabel(n) },
              { header: 'status', render: (n) => <NodeStatusCell node={n} /> },
              { header: 'IP', render: (n) => n.ip ?? <span className="text-slate-600">—</span> },
              { header: 'power', render: (n) => <NodePowerButtons node={n} onChanged={reload} /> },
              { header: 'created', render: (n) => formatTimestamp(n.created_at) },
              {
                header: '',
                render: (n) => <DeleteNodeButton nodeId={n.id} onDeleted={reload} />,
              },
            ]}
          />
        )}
      </Section>
    </div>
  )
}
