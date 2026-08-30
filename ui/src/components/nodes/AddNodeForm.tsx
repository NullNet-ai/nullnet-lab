import { useState } from 'react'
import type { Backend, Topology } from '../../api/types'

type Props = {
  topologies: Topology[]
  backends: Backend[]
  saving: boolean
  error: string | null
  onCancel: () => void
  onSave: (fields: {
    topologyId: string
    backendId: string
    name: string
    runsServer: boolean
    runsProxy: boolean
  }) => void
}

/** Clones a node off the chosen backend's golden template. The backend
 * itself validates the golden template is `ready` (409 if not) — this form
 * doesn't pre-filter the backend list down to only-ready ones, since the
 * error from a real attempt is just as clear and avoids a second query.
 *
 * Topology is optional: a node is a resource pooled on a backend first, not
 * owned by a Topology from creation — leaving it unset adds the node to the
 * pool `idle`. Server/proxy are independent checkboxes, not a single role
 * pick — a node can run both at once; every node also always runs
 * nullnet-client, which is implied and not a choice here. */
export function AddNodeForm({ topologies, backends, saving, error, onCancel, onSave }: Props) {
  const [topologyId, setTopologyId] = useState('')
  const [backendId, setBackendId] = useState('')
  const [name, setName] = useState('')
  const [runsServer, setRunsServer] = useState(false)
  const [runsProxy, setRunsProxy] = useState(false)

  const canSave = backendId && name.trim() && !saving

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault()
        if (canSave) onSave({ topologyId, backendId, name, runsServer, runsProxy })
      }}
    >
      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">backend</span>
        <select
          value={backendId}
          onChange={(e) => setBackendId(e.target.value)}
          className={selectClass}
        >
          <option value="">select a backend…</option>
          {backends.map((backend) => (
            <option key={backend.id} value={backend.id}>
              {backend.name}
            </option>
          ))}
        </select>
      </label>

      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">
          topology <span className="text-slate-600">(optional — leave unassigned for now)</span>
        </span>
        <select
          value={topologyId}
          onChange={(e) => setTopologyId(e.target.value)}
          className={selectClass}
        >
          <option value="">— unassigned —</option>
          {topologies.map((topology) => (
            <option key={topology.id} value={topology.id}>
              {topology.name}
            </option>
          ))}
        </select>
      </label>

      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">name</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="server-1"
          className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
        />
      </label>

      <div>
        <span className="mb-1 block text-sm text-slate-400">roles</span>
        <div className="flex items-center gap-4 text-slate-200">
          <label className="flex items-center gap-1.5">
            <input
              type="checkbox"
              checked={runsServer}
              onChange={(e) => setRunsServer(e.target.checked)}
            />
            server
          </label>
          <label className="flex items-center gap-1.5">
            <input
              type="checkbox"
              checked={runsProxy}
              onChange={(e) => setRunsProxy(e.target.checked)}
            />
            proxy
          </label>
          <span className="text-slate-500">+ client (always)</span>
        </div>
      </div>

      <div className="flex gap-2 pt-1">
        <button
          type="submit"
          disabled={!canSave}
          className="flex-1 rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'creating…' : 'create'}
        </button>
        <button
          type="button"
          onClick={onCancel}
          disabled={saving}
          className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          cancel
        </button>
      </div>
      {error && <p className="text-bad">{error}</p>}
    </form>
  )
}

const selectClass =
  'w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 focus:border-slate-500 focus:outline-none'
