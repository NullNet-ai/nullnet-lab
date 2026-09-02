import { useState } from 'react'
import type { Stack } from '../../api/types'
import { StatusBadge } from '../layout/StatusBadge'

/** Same shape as `TopologyDeployStatusCell` — no polling of its own,
 * `list_stacks` already returns `log`/`error_message` on every row, and
 * `App` polls the whole list while any row is still `applying`. Unlike a
 * Topology's `deploy_status`, a stack's `status` is never `null` — it's
 * `pending` before the first apply, not a bare dash. */
export function StackStatusCell({ stack }: { stack: Stack }) {
  const [showLog, setShowLog] = useState(false)

  return (
    <div>
      <StatusBadge status={stack.status} />
      {stack.error_message && <p className="mt-0.5 text-xs text-bad">{stack.error_message}</p>}
      {stack.log && (
        <button
          onClick={() => setShowLog((s) => !s)}
          className="mt-0.5 block text-xs text-slate-500 underline hover:text-slate-300"
        >
          {showLog ? 'hide log' : 'show log'}
        </button>
      )}
      {showLog && (
        <pre className="mt-1 max-h-40 max-w-md overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 text-xs text-slate-400">
          {stack.log}
        </pre>
      )}
    </div>
  )
}
