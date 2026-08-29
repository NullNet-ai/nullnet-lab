import { useState } from 'react'
import { API } from '../../api/client'

type Props = {
  nodeId: string
  onDeleted: () => void
}

/** Same shape as `DeleteBackendButton`: owns its own confirm/busy/error
 * state so the parent list doesn't need per-row state for every node. */
export function DeleteNodeButton({ nodeId, onDeleted }: Props) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const handleDelete = async () => {
    if (!window.confirm('Delete this node? This tears down its VM on the backend too.')) return
    setBusy(true)
    setError(null)
    try {
      const res = await fetch(`${API.nodes}/${nodeId}`, { method: 'DELETE' })
      if (!res.ok) throw new Error(await res.text())
      onDeleted()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div>
      <button
        onClick={handleDelete}
        disabled={busy}
        className="text-red-400 hover:text-red-300 disabled:opacity-50"
      >
        {busy ? 'deleting…' : 'delete'}
      </button>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
