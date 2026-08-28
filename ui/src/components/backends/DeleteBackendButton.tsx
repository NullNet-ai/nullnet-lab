import { useState } from 'react'
import { API } from '../../api/client'

type Props = {
  backendId: string
  /** Called after a successful delete so the parent list can refetch. */
  onDeleted: () => void
}

/** Row-level delete action. Owns its own confirm/busy/error state so
 * `BackendsSection` doesn't need to track per-row state for every backend
 * in the list — most deletes will be rejected by the backend itself (409,
 * "nodes still exist on it"), and that error belongs next to the row that
 * caused it, not as a single shared banner. */
export function DeleteBackendButton({ backendId, onDeleted }: Props) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const handleDelete = async () => {
    if (!window.confirm('Delete this backend?')) return
    setBusy(true)
    setError(null)
    try {
      const res = await fetch(`${API.backends}/${backendId}`, { method: 'DELETE' })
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
