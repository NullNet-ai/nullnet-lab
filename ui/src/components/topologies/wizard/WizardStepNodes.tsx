import { useState } from 'react'
import { API, fetchJson } from '../../../api/client'
import type { AssignNodeRequest, Backend, CreateTopologyRequest, Node, Topology } from '../../../api/types'
import { StatusBadge } from '../../layout/StatusBadge'

/** Step 1: name the topology and pick which already-provisioned, currently
 * unassigned nodes belong to it. Only pool nodes that are actually up
 * (`idle`) are selectable — one still `preparing`/`offline`/`error` is
 * listed but disabled, so it's clear *why* it can't be picked yet rather
 * than just missing from the list.
 *
 * Creates the real `Topology` row (and attaches the chosen nodes to it via
 * the same `PATCH /api/nodes/{id}/topology` `TopologyNodesPanel` already
 * uses) right here, on submit — every later step operates on that real
 * row, there's no separate client-only "draft" state to reconcile. */
export function WizardStepNodes({
  nodes,
  backends,
  onCreated,
}: {
  nodes: Node[]
  backends: Backend[]
  onCreated: (topologyId: string, nodeIds: string[]) => void
}) {
  const [name, setName] = useState('')
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const pool = nodes.filter((n) => n.topology_id === null)
  const available = pool.filter((n) => n.status === 'idle')
  const unavailable = pool.filter((n) => n.status !== 'idle')
  const backendName = (id: string) => backends.find((b) => b.id === id)?.name ?? id

  const toggle = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  const canSubmit = name.trim().length > 0 && selected.size > 0 && !saving

  const submit = async () => {
    setSaving(true)
    setError(null)
    try {
      const createBody: CreateTopologyRequest = { name }
      const topology = await fetchJson<Topology>(API.topologies, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(createBody),
      })

      const ids = [...selected]
      const results = await Promise.allSettled(
        ids.map((id) => {
          const body: AssignNodeRequest = { topology_id: topology.id }
          return fetchJson(`${API.nodes}/${id}/topology`, {
            method: 'PATCH',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify(body),
          })
        }),
      )
      const failed = results.filter((r): r is PromiseRejectedResult => r.status === 'rejected')
      if (failed.length > 0) {
        throw new Error(
          `topology "${topology.name}" was created, but ${failed.length} of ${ids.length} node(s) ` +
            `failed to attach (${failed.map((f) => (f.reason instanceof Error ? f.reason.message : String(f.reason))).join('; ')}) ` +
            `— fix this from the topology's own page, or discard it below and try again.`,
        )
      }
      onCreated(topology.id, ids)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="space-y-4">
      <p className="text-sm text-slate-400">
        Name the topology and pick which already-provisioned nodes belong to it. Create/provision more
        from the Nodes tab first if none of these are the ones you need.
      </p>

      <label className="block max-w-sm">
        <span className="mb-1 block text-sm text-slate-400">name</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="dev-topology"
          className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
        />
      </label>

      <div>
        <span className="mb-1.5 block text-sm text-slate-400">nodes</span>
        {pool.length === 0 ? (
          <p className="text-sm text-slate-500">
            — no unassigned nodes exist yet — create some from the Nodes tab first —
          </p>
        ) : (
          <div className="overflow-hidden rounded-lg border border-slate-800">
            {available.map((n) => (
              <label
                key={n.id}
                className="flex items-center gap-3 border-b border-slate-800 px-3 py-2 text-sm last:border-0 hover:bg-slate-800/40"
              >
                <input type="checkbox" checked={selected.has(n.id)} onChange={() => toggle(n.id)} />
                <span className="flex-1">{n.name}</span>
                <span className="text-xs text-slate-500">{backendName(n.backend_id)}</span>
                <span className="font-mono text-xs text-slate-500">{n.ip ?? '—'}</span>
              </label>
            ))}
            {unavailable.map((n) => (
              <div
                key={n.id}
                className="flex items-center gap-3 border-b border-slate-800 px-3 py-2 text-sm opacity-50 last:border-0"
              >
                <input type="checkbox" disabled />
                <span className="flex-1">{n.name}</span>
                <StatusBadge status={n.status} />
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="flex items-center gap-3 pt-1">
        <button
          onClick={submit}
          disabled={!canSubmit}
          className="rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'creating…' : 'next: check reachability →'}
        </button>
      </div>
      {error && <p className="text-bad">{error}</p>}
    </div>
  )
}
