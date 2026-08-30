import { useState } from 'react'

type Props = {
  saving: boolean
  error: string | null
  onCancel: () => void
  onSave: (name: string) => void
}

/** Just enough to give nodes somewhere to attach to — full Topology management
 * (build selection, secrets/CA view, deploy) is still Phase 6/9's to build. */
export function AddTopologyForm({ saving, error, onCancel, onSave }: Props) {
  const [name, setName] = useState('')
  const canSave = name.trim() && !saving

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault()
        if (canSave) onSave(name)
      }}
    >
      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">name</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="dev-topology"
          className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
        />
      </label>

      <div className="flex gap-2 pt-1">
        <button
          type="submit"
          disabled={!canSave}
          className="flex-1 rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'creating…' : 'create'}
        </button>
        <button
          type="button"
          onClick={onCancel}
          disabled={saving}
          className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          cancel
        </button>
      </div>
      {error && <p className="text-bad">{error}</p>}
    </form>
  )
}
