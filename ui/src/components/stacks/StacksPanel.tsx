import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { CreateStackRequest, Node, Stack, Topology, UpdateStackRequest } from '../../api/types'
import { Card } from '../layout/Card'
import { CreateStackForm } from './CreateStackForm'
import { StackActionsButtons } from './StackActionsButtons'
import { StackComposeEditor } from './StackComposeEditor'
import { StackStatusCell } from './StackStatusCell'

/** The Stacks block on `TopologyDetailPage` — define, pin to a node,
 * apply/update, and inspect the docker-compose workloads this Topology
 * owns. `stacks` is the flat `GET /api/stacks` list; filtered to this
 * Topology here, same as `TopologyNodesPanel` filters the flat node list. */
export function StacksPanel({
  topology,
  stacks,
  nodes,
  onChanged,
}: {
  topology: Topology
  stacks: Stack[]
  nodes: Node[]
  onChanged: () => void
}) {
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [pinBusy, setPinBusy] = useState<string | null>(null)
  const [pinError, setPinError] = useState<string | null>(null)

  const ownStacks = stacks.filter((s) => s.topology_id === topology.id)
  const ownNodes = nodes.filter((n) => n.topology_id === topology.id)
  const nodeName = (id: string | null) => (id ? (ownNodes.find((n) => n.id === id)?.name ?? id) : null)

  const create = async (fields: { name: string; nodeId: string; composeYaml: string }) => {
    setSaving(true)
    setSaveError(null)
    try {
      const body: CreateStackRequest = {
        topology_id: topology.id,
        name: fields.name,
        compose_yaml: fields.composeYaml,
        ...(fields.nodeId ? { node_id: fields.nodeId } : {}),
      }
      await fetchJson(API.stacks, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      setAdding(false)
      onChanged()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  const pin = async (stackId: string, nodeId: string) => {
    setPinBusy(stackId)
    setPinError(null)
    try {
      const body: UpdateStackRequest = { node_id: nodeId || null }
      await fetchJson(`${API.stacks}/${stackId}`, {
        method: 'PATCH',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      onChanged()
    } catch (e) {
      setPinError(e instanceof Error ? e.message : String(e))
    } finally {
      setPinBusy(null)
    }
  }

  return (
    <div>
      {ownStacks.length === 0 ? (
        <p className="text-sm text-slate-500">No Compose stacks defined for this topology.</p>
      ) : (
        <div className="space-y-3">
          {ownStacks.map((stack) => (
            <div key={stack.id} className="rounded-lg border border-slate-800 p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <span className="font-medium">{stack.name}</span>
                  <StackStatusCell stack={stack} />
                </div>
                <StackActionsButtons stack={stack} onChanged={onChanged} />
              </div>
              <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-slate-400">
                <span>node:</span>
                <select
                  value={stack.node_id ?? ''}
                  disabled={pinBusy === stack.id}
                  onChange={(e) => pin(stack.id, e.target.value)}
                  className="rounded border border-slate-700 bg-slate-950 px-1.5 py-0.5 text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
                >
                  <option value="">— unpinned —</option>
                  {ownNodes.map((node) => (
                    <option key={node.id} value={node.id}>
                      {node.name}
                    </option>
                  ))}
                </select>
                {stack.node_id && !ownNodes.some((n) => n.id === stack.node_id) && (
                  <span className="text-warn">pinned to {nodeName(stack.node_id)}, no longer on this topology</span>
                )}
              </div>
              <div className="mt-2">
                <StackComposeEditor stack={stack} onChanged={onChanged} />
              </div>
            </div>
          ))}
        </div>
      )}
      {pinError && <p className="mt-1.5 text-xs text-bad">{pinError}</p>}

      {adding ? (
        <div className="mt-3">
          <Card>
            <CreateStackForm
              nodes={ownNodes}
              saving={saving}
              error={saveError}
              onCancel={() => setAdding(false)}
              onSave={create}
            />
          </Card>
        </div>
      ) : (
        <button
          onClick={() => setAdding(true)}
          className="mt-3 rounded-lg border border-slate-700 px-2.5 py-1 text-xs text-slate-300 hover:border-slate-500"
        >
          + new stack
        </button>
      )}
    </div>
  )
}
