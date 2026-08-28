import { useEffect, useState } from 'react'

type BuilderConfig = {
  kind: string | null
  known_kinds: string[]
}

export default function App() {
  const [config, setConfig] = useState<BuilderConfig | null>(null)
  const [selected, setSelected] = useState('')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [editing, setEditing] = useState(false)

  const load = () => {
    fetch('/api/builder-config')
      .then((res) => res.json())
      .then((data: BuilderConfig) => {
        setConfig(data)
        setSelected(data.kind ?? data.known_kinds[0] ?? '')
      })
      .catch(() => setError('could not reach the backend'))
  }

  useEffect(load, [])

  const save = () => {
    setSaving(true)
    setError(null)
    fetch('/api/builder-config', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: selected }),
    })
      .then((res) => {
        if (!res.ok) throw new Error(`save failed (${res.status})`)
        setEditing(false)
        load()
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setSaving(false))
  }

  return (
    <div className="flex min-h-screen items-center justify-center bg-slate-950 text-slate-100">
      <div className="w-full max-w-md rounded-xl border border-slate-800 bg-slate-900 p-8 shadow-xl">
        <h1 className="text-2xl font-bold">nullnet-lab</h1>

        {config === null ? (
          <p className="mt-4 text-slate-400">loading…</p>
        ) : config.kind === null || editing ? (
          <>
            <p className="mt-4 text-slate-300">
              Choose how nullnet gets built. This is a one-time setup choice
              — you can change it later.
            </p>
            <div className="mt-4 space-y-2">
              {config.known_kinds.map((kind) => (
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
                onClick={save}
                disabled={saving || !selected}
                className="flex-1 rounded-lg bg-blue-600 px-4 py-2 font-medium text-white hover:bg-blue-500 disabled:opacity-50"
              >
                {saving ? 'saving…' : 'save'}
              </button>
              {config.kind !== null && (
                <button
                  onClick={() => setEditing(false)}
                  disabled={saving}
                  className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
                >
                  cancel
                </button>
              )}
            </div>
          </>
        ) : (
          <p className="mt-4 text-slate-300">
            Builder:{' '}
            <span className="font-mono text-emerald-400">{config.kind}</span>
            {' '}
            <button
              onClick={() => {
                setSelected(config.kind ?? '')
                setEditing(true)
              }}
              className="text-blue-400 underline hover:text-blue-300"
            >
              change
            </button>
          </p>
        )}

        {error && <p className="mt-4 text-red-400">{error}</p>}
      </div>
    </div>
  )
}
