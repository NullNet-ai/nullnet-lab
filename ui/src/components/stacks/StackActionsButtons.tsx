import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Stack } from '../../api/types'

/** Apply/update/delete for one Stack — same busy/error pattern as
 * `DeployTopologyButton`/`NodePowerButtons`. "apply" pushes (possibly
 * edited) compose content and runs `docker compose up -d`, no pull;
 * "update" additionally `docker compose pull`s first — kept as two
 * distinct buttons so a routine "apply my edit" click never silently
 * re-pulls a `:latest` tag. Both are disabled unless the stack is pinned
 * to a node — the backend's own `409` text explains why if that's ever
 * bypassed (e.g. a stale row). */
export function StackActionsButtons({ stack, onChanged }: { stack: Stack; onChanged: () => void }) {
  const [busy, setBusy] = useState<'apply' | 'update' | 'delete' | null>(null)
  const [error, setError] = useState<string | null>(null)

  const run = async (action: 'apply' | 'update' | 'delete') => {
    if (action === 'delete' && !window.confirm('Delete this stack? Anything it deployed is torn down.')) {
      return
    }
    setBusy(action)
    setError(null)
    try {
      if (action === 'delete') {
        const res = await fetch(`${API.stacks}/${stack.id}`, { method: 'DELETE' })
        if (!res.ok) throw new Error(await res.text())
      } else {
        await fetchJson(`${API.stacks}/${stack.id}/${action}`, { method: 'POST' })
      }
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(null)
    }
  }

  const disabled = !!busy || stack.status === 'applying' || !stack.node_id

  return (
    <div>
      <div className="flex gap-2 text-xs">
        <button onClick={() => run('apply')} disabled={disabled} className={btnClass}>
          {busy === 'apply' || stack.status === 'applying' ? 'applying…' : 'apply'}
        </button>
        <button onClick={() => run('update')} disabled={disabled} className={btnClass}>
          {busy === 'update' ? 'updating…' : 'update'}
        </button>
        <button onClick={() => run('delete')} disabled={!!busy} className="text-bad hover:brightness-110 disabled:opacity-40">
          {busy === 'delete' ? 'deleting…' : 'delete'}
        </button>
      </div>
      {error && <p className="mt-0.5 text-xs text-bad">{error}</p>}
    </div>
  )
}

const btnClass = 'text-slate-300 hover:text-slate-100 disabled:opacity-40'
