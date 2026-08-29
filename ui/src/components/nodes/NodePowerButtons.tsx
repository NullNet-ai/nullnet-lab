import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Node, NodePowerAction } from '../../api/types'

/** Start/stop/restart for an already-provisioned node — disabled entirely
 * while `remote_ref` isn't set yet (still provisioning, or provisioning
 * never got far enough to create anything on the backend). */
export function NodePowerButtons({ node, onChanged }: { node: Node; onChanged: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const act = async (action: NodePowerAction) => {
    setBusy(true)
    setError(null)
    try {
      await fetchJson(`${API.nodes}/${node.id}/power`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ action }),
      })
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  const disabled = busy || !node.remote_ref

  return (
    <div>
      <div className="flex gap-2 text-xs">
        <button onClick={() => act('start')} disabled={disabled} className={btnClass}>
          start
        </button>
        <button onClick={() => act('stop')} disabled={disabled} className={btnClass}>
          stop
        </button>
        <button onClick={() => act('restart')} disabled={disabled} className={btnClass}>
          restart
        </button>
      </div>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}

const btnClass = 'text-slate-300 hover:text-slate-100 disabled:opacity-40'
