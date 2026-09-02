import { useState } from 'react'
import { API } from '../../api/client'

/** Same image, no pull — for a pull-and-recreate, see a Stack's own
 * "update" action (`StackActionsButtons`) instead, one level up. */
export function RestartContainerButton({
  nodeId,
  containerName,
  onChanged,
}: {
  nodeId: string
  containerName: string
  onChanged: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const restart = async () => {
    setBusy(true)
    setError(null)
    try {
      const res = await fetch(`${API.nodes}/${nodeId}/containers/${encodeURIComponent(containerName)}/restart`, {
        method: 'POST',
      })
      if (!res.ok) throw new Error(await res.text())
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div>
      <button
        onClick={restart}
        disabled={busy}
        className="text-xs text-slate-300 hover:text-slate-100 disabled:opacity-40"
      >
        {busy ? 'restarting…' : 'restart'}
      </button>
      {error && <p className="mt-0.5 text-xs text-bad">{error}</p>}
    </div>
  )
}
