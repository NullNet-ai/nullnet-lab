import { useState } from 'react'
import { API } from '../../api/client'

/** Same shape as `DeleteNodeButton`/`DeleteBackendButton`. The backend
 * refuses (`409`) while a deploy is currently running for this Topology,
 * surfaced here as plain text same as everywhere else — and best-effort
 * tears down anything actually deployed to its nodes before freeing them
 * back to the pool. */
export function DeleteTopologyButton({
  topologyId,
  onDeleted,
}: {
  topologyId: string
  onDeleted: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const handleDelete = async () => {
    if (
      !window.confirm(
        'Delete this topology? Its nodes free back to the pool and get any deployed services cleaned up.',
      )
    )
      return
    setBusy(true)
    setError(null)
    try {
      const res = await fetch(`${API.topologies}/${topologyId}`, { method: 'DELETE' })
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
