import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Entry } from '../../api/types'

/** Triggers `deploy::run` for this Entry — same busy/error pattern as
 * `NodePowerButtons`. The backend does its own precondition checks (a
 * successful build, exactly one server + one proxy node up) and returns
 * their failure as plain text on `409`, which this just surfaces as-is
 * rather than trying to duplicate that logic client-side. */
export function DeployEntryButton({ entry, onChanged }: { entry: Entry; onChanged: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const deploy = async () => {
    setBusy(true)
    setError(null)
    try {
      await fetchJson(`${API.entries}/${entry.id}/deploy`, { method: 'POST' })
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  const disabled = busy || entry.deploy_status === 'deploying'

  return (
    <div>
      <button
        onClick={deploy}
        disabled={disabled}
        className="rounded-lg border border-slate-700 px-2 py-1 text-xs text-slate-300 hover:border-slate-500 disabled:opacity-50"
      >
        {entry.deploy_status === 'deploying' ? 'deploying…' : 'deploy'}
      </button>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
