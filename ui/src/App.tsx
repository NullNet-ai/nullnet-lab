import { useEffect, useState } from 'react'

type BuilderConfig = {
  kind: string | null
  known_kinds: string[]
}

type HardwareReport = {
  total_ram_gb: number
  free_disk_gb: number
  cpu_cores: number
  ok: boolean
  reasons: string[]
}

type SoftwareGate = {
  builder: string
  ok: boolean
  missing: string[]
}

type Capability = {
  hardware: HardwareReport
  software: SoftwareGate | null
}

export default function App() {
  const [config, setConfig] = useState<BuilderConfig | null>(null)
  const [capability, setCapability] = useState<Capability | null>(null)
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

    // Live each time, not cached from the first load — which builder is
    // configured (and so which gate applies) can change via `save` below.
    fetch('/api/capability')
      .then((res) => res.json())
      .then((data: Capability) => setCapability(data))
      .catch(() => {})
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
      .then(async (res) => {
        if (!res.ok) throw new Error(await res.text())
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

        {capability && (
          <div className="mt-6 space-y-1 border-t border-slate-800 pt-4 text-sm">
            <p className={capability.hardware.ok ? 'text-emerald-400' : 'text-red-400'}>
              hardware: {capability.hardware.ok ? 'ok' : 'FAILED'}{' '}
              <span className="text-slate-500">
                ({capability.hardware.total_ram_gb.toFixed(1)} GB RAM,{' '}
                {capability.hardware.free_disk_gb.toFixed(1)} GB free disk,{' '}
                {capability.hardware.cpu_cores} CPU core(s))
              </span>
            </p>
            {!capability.hardware.ok && (
              <ul className="list-disc pl-5 text-red-400">
                {capability.hardware.reasons.map((reason) => (
                  <li key={reason}>{reason}</li>
                ))}
              </ul>
            )}

            {capability.software ? (
              <>
                <p className={capability.software.ok ? 'text-emerald-400' : 'text-amber-400'}>
                  software ({capability.software.builder}):{' '}
                  {capability.software.ok ? 'ok' : 'LOCKED'}
                </p>
                {!capability.software.ok && (
                  <ul className="list-disc pl-5 text-amber-400">
                    {capability.software.missing.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                )}
              </>
            ) : (
              <p className="text-slate-500">software: no builder configured yet</p>
            )}
          </div>
        )}

        {error && <p className="mt-4 text-red-400">{error}</p>}
      </div>
    </div>
  )
}
