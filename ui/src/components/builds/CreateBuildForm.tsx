import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Topology, TriggerBuildRequest } from '../../api/types'
import { GitRefSelect } from './GitRefSelect'

/** The Builds tab's own "trigger a build" form — same underlying call as
 * `TriggerBuildForm` on a Topology's own page (`POST /api/topologies/{id}/
 * build`, which is inherently per-Topology: it also points that Topology's
 * `current_build_id` at the result), just with an explicit Topology picker
 * up front since there's no Topology already in scope here. */
export function CreateBuildForm({
  topologies,
  onCancel,
  onCreated,
}: {
  topologies: Topology[]
  onCancel: () => void
  onCreated: () => void
}) {
  const [topologyId, setTopologyId] = useState(topologies[0]?.id ?? '')
  const [gitRef, setGitRef] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const create = async () => {
    setBusy(true)
    setError(null)
    try {
      const body: TriggerBuildRequest = { git_ref: gitRef }
      await fetchJson(`${API.topologies}/${topologyId}/build`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      onCreated()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  if (topologies.length === 0) {
    return <p className="text-sm text-slate-500">— create a topology first —</p>
  }

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <select
          value={topologyId}
          onChange={(e) => setTopologyId(e.target.value)}
          disabled={busy}
          className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
        >
          {topologies.map((t) => (
            <option key={t.id} value={t.id}>
              {t.name}
            </option>
          ))}
        </select>
        <GitRefSelect
          value={gitRef}
          onChange={setGitRef}
          disabled={busy}
          className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
        />
        <button
          onClick={create}
          disabled={busy || !topologyId || !gitRef.trim()}
          className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {busy ? 'building…' : 'build'}
        </button>
        <button
          onClick={onCancel}
          disabled={busy}
          className="rounded-lg border border-slate-700 px-3.5 py-1.5 text-sm text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          cancel
        </button>
      </div>
      {error && <p className="text-xs text-bad">{error}</p>}
    </div>
  )
}
