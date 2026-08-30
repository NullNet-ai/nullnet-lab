import { useState } from 'react'
import { API } from '../../api/client'

type Props = {
  buildId: string
  /** Called after a successful delete — `BuildDetailPage` navigates back
   * to the list and refetches it, same shape as every other resource's
   * delete button. */
  onDeleted: () => void
}

/** Same shape as `DeleteBackendButton`/`DeleteTopologyButton`/
 * `DeleteNodeButton`: owns its own confirm/busy/error state, surfacing
 * the backend's real rejection text inline (most rejections here will be
 * a 409 — the build is still queued/running, or a Topology currently
 * points its `current_build_id` at it) rather than a bare failed request. */
export function DeleteBuildButton({ buildId, onDeleted }: Props) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const handleDelete = async () => {
    if (!window.confirm('Delete this build? Its packaged files are removed too.')) return
    setBusy(true)
    setError(null)
    try {
      const res = await fetch(`${API.builds}/${buildId}`, { method: 'DELETE' })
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
        className="rounded-lg border border-bad/35 px-3 py-1.5 text-sm text-bad hover:bg-bad/10 disabled:opacity-50"
      >
        {busy ? 'deleting…' : 'delete build'}
      </button>
      {error && <p className="mt-1 max-w-xs text-xs text-bad">{error}</p>}
    </div>
  )
}
