import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Build, SetTopologyBuildRequest, Topology } from '../../api/types'

/** Points this Topology's `current_build_id` at any existing **Success**
 * build — independent of `TriggerBuildForm`, which always builds a new one.
 * This is what actually unblocks "deploy a different build": `trigger_deploy`
 * already deploys whatever `current_build_id` points at, it just had no way
 * to be pointed anywhere but the one build that happened to finish most
 * recently. Renders nothing if there's no successful build yet to pick. */
export function SelectTopologyBuildForm({
  topology,
  builds,
  onChanged,
}: {
  topology: Topology
  builds: Build[]
  onChanged: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const successfulBuilds = builds.filter((b) => b.status === 'success')
  if (successfulBuilds.length === 0) return null

  const select = async (buildId: string) => {
    if (!buildId) return
    setBusy(true)
    setError(null)
    try {
      const body: SetTopologyBuildRequest = { build_id: buildId }
      await fetchJson(`${API.topologies}/${topology.id}/build`, {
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
        value=""
        disabled={busy}
        onChange={(e) => select(e.target.value)}
        className="rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-xs text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
      >
        <option value="">use existing build…</option>
        {successfulBuilds.map((b) => (
          <option key={b.id} value={b.id} disabled={b.id === topology.current_build_id}>
            {b.git_ref} ({b.id.slice(0, 8)}
            {b.id === topology.current_build_id ? ', current' : ''})
          </option>
        ))}
      </select>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
