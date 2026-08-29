import { useState } from 'react'
import type { Build } from '../../api/types'
import { StatusBadge } from '../overview/StatusBadge'

/** Same shape as `NodeStatusCell`/`TopologyDeployStatusCell` — no polling of
 * its own, `list_builds` already returns `log`/`error_message` on every
 * row, and `BuildsSection` polls the whole list while any row is still
 * `pending`/`building` (queued behind another build now has somewhere
 * real to show progress, instead of just sitting at "pending" silently). */
export function BuildStatusCell({ build }: { build: Build }) {
  const [showLog, setShowLog] = useState(false)

  return (
    <div>
      <StatusBadge status={build.status} />
      {build.error_message && <p className="mt-0.5 text-xs text-red-400">{build.error_message}</p>}
      {build.log && (
        <button
          onClick={() => setShowLog((s) => !s)}
          className="mt-0.5 block text-xs text-slate-500 underline hover:text-slate-300"
        >
          {showLog ? 'hide log' : 'show log'}
        </button>
      )}
      {showLog && (
        <pre className="mt-1 max-h-40 max-w-md overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 text-xs text-slate-400">
          {build.log}
        </pre>
      )}
    </div>
  )
}
