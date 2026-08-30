import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Topology, TriggerDeployRequest } from '../../api/types'

/** Triggers `deploy::run` for this Topology — same busy/error pattern as
 * `NodePowerButtons`. The backend does its own precondition checks (a
 * successful build, exactly one server + one proxy node up) and returns
 * their failure as plain text on `409`, which this just surfaces as-is
 * rather than trying to duplicate that logic client-side.
 *
 * "wipe database" defaults unchecked (preserve) — nullnet-server is the
 * only role with a database, and it's untouched by the binary/service wipe
 * every deploy already does to each node (see `deploy::clean_node`).
 * Checking it also removes that database before redeploying, for a
 * genuinely from-scratch deploy (fresh admin bootstrap, no leftover users/
 * config) — same `window.confirm` guard as this app's delete buttons,
 * since it's the one destructive choice hiding inside an otherwise routine
 * action. */
export function DeployTopologyButton({ topology, onChanged }: { topology: Topology; onChanged: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [wipeDatabase, setWipeDatabase] = useState(false)

  const deploy = async () => {
    if (wipeDatabase && !window.confirm("Wipe nullnet-server's database before deploying? All users/config on it are lost.")) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const body: TriggerDeployRequest = { wipe_database: wipeDatabase }
      await fetchJson(`${API.topologies}/${topology.id}/deploy`, {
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

  const disabled = busy || topology.deploy_status === 'deploying'

  return (
    <div>
      <div className="flex items-center gap-2">
        <button
          onClick={deploy}
          disabled={disabled}
          className="rounded-lg border border-slate-700 px-2 py-1 text-xs text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          {topology.deploy_status === 'deploying' ? 'deploying…' : 'deploy'}
        </button>
        <label className="flex items-center gap-1.5 text-xs text-slate-400">
          <input
            type="checkbox"
            checked={wipeDatabase}
            disabled={disabled}
            onChange={(e) => setWipeDatabase(e.target.checked)}
          />
          wipe database
        </label>
      </div>
      {wipeDatabase && (
        <p className="mt-0.5 text-xs text-warn">
          deletes nullnet-server's existing database — all users/config on it are lost.
        </p>
      )}
      {error && <p className="mt-0.5 text-xs text-bad">{error}</p>}
    </div>
  )
}
