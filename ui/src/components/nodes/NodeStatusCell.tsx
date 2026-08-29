import { useState } from 'react'
import type { Node } from '../../api/types'
import { StatusBadge } from '../overview/StatusBadge'

/** Unlike `GoldenTemplateStatusCell`, this needs no polling of its own —
 * `list_nodes` already returns `log`/`error_message` on every row, and
 * `NodesSection` itself polls the whole list while any node is still
 * provisioning (see there). */
export function NodeStatusCell({ node }: { node: Node }) {
  const [showLog, setShowLog] = useState(false)

  return (
    <div>
      <StatusBadge status={node.status} />
      {node.error_message && <p className="mt-0.5 text-xs text-red-400">{node.error_message}</p>}
      {node.log && (
        <button
          onClick={() => setShowLog((s) => !s)}
          className="mt-0.5 block text-xs text-slate-500 underline hover:text-slate-300"
        >
          {showLog ? 'hide log' : 'show log'}
        </button>
      )}
      {showLog && (
        <pre className="mt-1 max-h-40 max-w-md overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 text-xs text-slate-400">
          {node.log}
        </pre>
      )}
    </div>
  )
}
