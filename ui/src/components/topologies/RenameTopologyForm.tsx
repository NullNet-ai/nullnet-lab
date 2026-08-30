import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Topology, UpdateTopologyRequest } from '../../api/types'

/** Click-to-edit name for one Topology row — `PATCH /api/topologies/{id}`.
 * Same busy/error/`onChanged` pattern as everywhere else in this file, just
 * with a plain-text/input toggle instead of an always-visible form, since
 * the name is also this row's primary label. */
export function RenameTopologyForm({ topology, onChanged }: { topology: Topology; onChanged: () => void }) {
  const [editing, setEditing] = useState(false)
  const [name, setName] = useState(topology.name)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const save = async () => {
    const trimmed = name.trim()
    if (!trimmed || trimmed === topology.name) {
      setEditing(false)
      setName(topology.name)
      return
    }
    setBusy(true)
    setError(null)
    try {
      const body: UpdateTopologyRequest = { name: trimmed }
      await fetchJson(`${API.topologies}/${topology.id}`, {
        method: 'PATCH',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      setEditing(false)
      onChanged()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  if (!editing) {
    return (
      <button
        onClick={() => {
          setName(topology.name)
          setEditing(true)
        }}
        className="text-left hover:underline"
        title="rename"
      >
        {topology.name}
      </button>
    )
  }

  return (
    <div>
      <div className="flex gap-1.5">
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          disabled={busy}
          autoFocus
          onKeyDown={(e) => {
            if (e.key === 'Enter') save()
            if (e.key === 'Escape') {
              setName(topology.name)
              setEditing(false)
            }
          }}
          className="w-32 rounded-lg border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 focus:border-slate-500 focus:outline-none disabled:opacity-50"
        />
        <button
          onClick={save}
          disabled={busy || !name.trim()}
          className="rounded-lg border border-slate-700 px-2 py-1 text-xs text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          {busy ? 'saving…' : 'save'}
        </button>
      </div>
      {error && <p className="mt-0.5 text-xs text-red-400">{error}</p>}
    </div>
  )
}
