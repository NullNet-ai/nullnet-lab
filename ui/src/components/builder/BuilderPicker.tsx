import { useState } from 'react'

type Props = {
  knownKinds: string[]
  initialKind: string | null
  saving: boolean
  error: string | null
  /** Only true once a kind is already persisted — nothing to cancel back
   * to on first run. */
  canCancel: boolean
  onCancel: () => void
  onSave: (kind: string) => void
}

/** The one-time (or "change it later") builder-kind form. */
export function BuilderPicker({
  knownKinds,
  initialKind,
  saving,
  error,
  canCancel,
  onCancel,
  onSave,
}: Props) {
  const [selected, setSelected] = useState(initialKind ?? knownKinds[0] ?? '')

  return (
    <>
      <p className="text-slate-300">
        Choose how nullnet gets built. This is a one-time setup choice — you
        can change it later.
      </p>
      <div className="mt-4 space-y-2">
        {knownKinds.map((kind) => (
          <label
            key={kind}
            className="flex cursor-pointer items-center gap-2 rounded-lg border border-slate-700 p-3 hover:border-slate-500"
          >
            <input
              type="radio"
              name="builder-kind"
              value={kind}
              checked={selected === kind}
              onChange={() => setSelected(kind)}
            />
            <span className="font-mono capitalize">{kind}</span>
          </label>
        ))}
        <label className="flex items-center gap-2 rounded-lg border border-slate-800 p-3 text-slate-600">
          <input type="radio" disabled />
          <span className="font-mono">remote (coming soon)</span>
        </label>
      </div>
      <div className="mt-4 flex gap-2">
        <button
          onClick={() => onSave(selected)}
          disabled={saving || !selected}
          className="flex-1 rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'saving…' : 'save'}
        </button>
        {canCancel && (
          <button
            onClick={onCancel}
            disabled={saving}
            className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
          >
            cancel
          </button>
        )}
      </div>
      {error && <p className="mt-4 text-bad">{error}</p>}
    </>
  )
}
