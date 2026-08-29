import { useState } from 'react'
import type { Entry } from '../../api/types'
import { StatusBadge } from '../overview/StatusBadge'

/** Same shape as `NodeStatusCell` — no polling of its own, `list_entries`
 * already returns `deploy_log`/`deploy_error` on every row, and
 * `EntriesSection` polls the whole list while any row is still deploying.
 * Unlike a node, `deploy_status` can be `null` (never deployed yet), which
 * renders as a plain dash rather than a badge. */
export function EntryDeployStatusCell({ entry }: { entry: Entry }) {
  const [showLog, setShowLog] = useState(false)

  if (entry.deploy_status === null) {
    return <span className="text-slate-600">— not deployed —</span>
  }

  return (
    <div>
      <StatusBadge status={entry.deploy_status} />
      {entry.deploy_error && <p className="mt-0.5 text-xs text-red-400">{entry.deploy_error}</p>}
      {entry.deploy_log && (
        <button
          onClick={() => setShowLog((s) => !s)}
          className="mt-0.5 block text-xs text-slate-500 underline hover:text-slate-300"
        >
          {showLog ? 'hide log' : 'show log'}
        </button>
      )}
      {showLog && (
        <pre className="mt-1 max-h-40 max-w-md overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 text-xs text-slate-400">
          {entry.deploy_log}
        </pre>
      )}
    </div>
  )
}
