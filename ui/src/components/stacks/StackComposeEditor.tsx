import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Stack, UpdateStackRequest } from '../../api/types'

/** Expandable compose-file editor — `PATCH /api/stacks/{id}`. Collapsed by
 * default (same "show log" toggle shape as `TopologyDeployStatusCell`/
 * `TopologyConfigForm`). Saving only updates what's stored — it doesn't
 * itself apply the change to the node; that's `StackActionsButtons`'
 * "apply" button, deliberately kept separate so an edit can be reviewed
 * before it's pushed anywhere. */
export function StackComposeEditor({ stack, onChanged }: { stack: Stack; onChanged: () => void }) {
  const [open, setOpen] = useState(false)
  const [value, setValue] = useState(stack.compose_yaml)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const save = async () => {
    setBusy(true)
    setError(null)
    try {
      const body: UpdateStackRequest = { compose_yaml: value }
      await fetchJson(`${API.stacks}/${stack.id}`, {
        method: 'PATCH',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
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
        onClick={() => setOpen((o) => !o)}
        className="text-xs text-slate-500 underline hover:text-slate-300"
      >
        {open ? 'hide compose file' : 'edit compose file'}
      </button>
      {open && (
        <div className="mt-1 space-y-1.5">
          <textarea
            value={value}
            onChange={(e) => setValue(e.target.value)}
            rows={10}
            spellCheck={false}
            placeholder={'services:\n  web:\n    image: nginx:latest\n    ports:\n      - "8080:80"\n'}
            className="w-full rounded-lg border border-slate-700 bg-slate-950 p-2 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
          />
          <button
            onClick={save}
            disabled={busy}
            className="rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-300 hover:border-slate-500 disabled:opacity-50"
          >
            {busy ? 'saving…' : 'save'}
          </button>
          {error && <p className="text-xs text-bad">{error}</p>}
        </div>
      )}
    </div>
  )
}
