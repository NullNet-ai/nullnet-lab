import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Topology, TriggerBuildRequest } from '../../api/types'
import { BuilderConfigPanel } from '../builder/BuilderConfigPanel'
import { GitRefSelect } from '../builds/GitRefSelect'

/** Builds nullnet from a git ref and, once it succeeds, points this Topology's
 * `current_build_id` at the result — same busy/error pattern as
 * `NodePowerButtons`, collapsed into an inline form since it only takes one
 * field (a `GitRefSelect`, shared with `CreateBuildForm` on the Builds tab). */
export function TriggerBuildForm({ topology, onChanged }: { topology: Topology; onChanged: () => void }) {
  const [gitRef, setGitRef] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const trigger = async () => {
    setBusy(true)
    setError(null)
    try {
      const body: TriggerBuildRequest = { git_ref: gitRef }
      await fetchJson(`${API.topologies}/${topology.id}/build`, {
        method: 'POST',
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
      <div className="flex gap-1.5">
        <BuilderConfigPanel>
          <GitRefSelect
            value={gitRef}
            onChange={setGitRef}
            disabled={busy}
            className="w-32 rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none disabled:opacity-50"
          />
          <button
            onClick={trigger}
            disabled={busy || !gitRef.trim()}
            className="rounded-lg border border-slate-700 px-2 py-1 text-xs text-slate-300 hover:border-slate-500 disabled:opacity-50"
          >
            {busy ? 'building…' : 'build'}
          </button>
        </BuilderConfigPanel>
      </div>
      {error && <p className="mt-0.5 text-xs text-bad">{error}</p>}
    </div>
  )
}
