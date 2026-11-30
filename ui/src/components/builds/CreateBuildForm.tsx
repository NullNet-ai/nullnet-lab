import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { CreateBuildRequest, Topology } from '../../api/types'
import { BuilderConfigPanel } from '../builder/BuilderConfigPanel'
import { GitRefSelect } from './GitRefSelect'

const UNASSIGNED = ''

/** The Builds tab's own "trigger a build" form. Topology is optional here —
 * "— none, assign later —" hits the standalone `POST /api/builds` (not
 * tied to any Topology; assign it afterwards from that Topology's own page
 * once it succeeds), while picking one hits the same per-Topology
 * `POST /api/topologies/{id}/build` that `TriggerBuildForm` uses (which
 * also points that Topology's `current_build_id` at the result). */
export function CreateBuildForm({
  topologies,
  onCancel,
  onCreated,
}: {
  topologies: Topology[]
  onCancel: () => void
  onCreated: () => void
}) {
  const [topologyId, setTopologyId] = useState<string>(UNASSIGNED)
  const [gitRef, setGitRef] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const create = async () => {
    setBusy(true)
    setError(null)
    try {
      const body: CreateBuildRequest = { git_ref: gitRef }
      const url = topologyId === UNASSIGNED ? API.builds : `${API.topologies}/${topologyId}/build`
      await fetchJson(url, {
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

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <select
          value={topologyId}
          onChange={(e) => setTopologyId(e.target.value)}
          disabled={busy}
          className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
        >
          <option value={UNASSIGNED}>— none, assign later —</option>
          {topologies.map((t) => (
            <option key={t.id} value={t.id}>
              {t.name}
            </option>
          ))}
        </select>
        <BuilderConfigPanel>
          <GitRefSelect
            value={gitRef}
            onChange={setGitRef}
            disabled={busy}
            className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
          />
          <button
            onClick={create}
            disabled={busy || !gitRef.trim()}
            className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
          >
            {busy ? 'building…' : 'build'}
          </button>
        </BuilderConfigPanel>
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
