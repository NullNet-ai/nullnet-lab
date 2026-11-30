import { useState } from 'react'
import { fetchJson } from './api/client'

export function CiSettings({server, worker, onSaved, onBack}: {
  server: string; worker: string; onSaved: () => void; onBack?: () => void
}) {
  const [first, setFirst] = useState(server)
  const [second, setSecond] = useState(worker)
  const [key, setKey] = useState<File | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const input = 'rounded-md border border-slate-600 bg-slate-950 px-3 py-2'
  return <form className="space-y-4 rounded-lg border border-slate-700 bg-slate-900 p-5"
    onSubmit={async e => {
      e.preventDefault()
      if (!key) return
      setBusy(true); setError('')
      try {
        await fetchJson('/api/ci/settings', {method: 'POST', headers: {'Content-Type':'application/json'},
          body: JSON.stringify({server: first.trim(), worker: second.trim(), private_key: await key.text()})})
        onSaved()
      } catch (err) { setError(err instanceof Error ? err.message : String(err)) }
      finally { setBusy(false) }
    }}>
    <h2 className="font-display text-xl">Node settings</h2>
    <label className="grid gap-1">Server and proxy IPv4 address
      <input required className={input} value={first} onChange={e => setFirst(e.target.value)} />
    </label>
    <label className="grid gap-1">Second workload node IPv4 address
      <input required className={input} value={second} onChange={e => setSecond(e.target.value)} />
    </label>
    <label className="grid gap-1">Root SSH private key for both nodes
      <input required type="file" className={input} onChange={e => setKey(e.target.files?.[0] ?? null)} />
    </label>
    <p className="text-sm text-slate-400">Use a dedicated lab key. Saving verifies SSH access and Docker on both nodes.</p>
    {error && <p role="alert" className="text-bad">{error}</p>}
    <div className="flex gap-4">
      <button className="rounded-md bg-accent px-4 py-2 text-slate-950 disabled:opacity-50" disabled={busy || !key || !first || !second}>
        {busy ? 'Checking nodes…' : 'Verify and save'}
      </button>
      {onBack && <button type="button" disabled={busy} onClick={onBack}>Back</button>}
    </div>
  </form>
}
