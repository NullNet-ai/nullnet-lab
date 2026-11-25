import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Topology, UpdateTopologyRequest } from '../../api/types'

/** Defaults `deploy::env_template.rs` falls back to when a Topology has no
 * override on record — shown as placeholders so an operator sees what
 * they'd get without setting anything. Kept in sync with `env_template.rs`
 * by hand — there's no live endpoint that reports these back. */
const DEFAULTS = {
  net_type: 'VXLAN',
  ingress_tcp_ports: '22,2377,7946,50051,8080,80,443',
  ingress_udp_ports: '7946,4789,68',
  egress_tcp_ports: '80,443,2377,7946',
  egress_udp_ports: '53,123,7946,4789,67',
}

type Field = keyof typeof DEFAULTS

const FIELDS: { key: Field; label: string }[] = [
  { key: 'net_type', label: 'NET_TYPE' },
  { key: 'ingress_tcp_ports', label: 'ingress TCP' },
  { key: 'ingress_udp_ports', label: 'ingress UDP' },
  { key: 'egress_tcp_ports', label: 'egress TCP' },
  { key: 'egress_udp_ports', label: 'egress UDP' },
]

/** Expandable per-Topology override editor for the values that used to be
 * hardcoded constants in `env_template.rs` — `PATCH /api/topologies/{id}`.
 * Collapsed by default (same "show log" toggle shape as
 * `TopologyDeployStatusCell`) since most Topologies never need to touch
 * this. Only takes effect on the *next* deploy — it doesn't retroactively
 * change what's already running. */
export function TopologyConfigForm({ topology, onChanged }: { topology: Topology; onChanged: () => void }) {
  const [open, setOpen] = useState(false)
  const [values, setValues] = useState({
    net_type: topology.net_type ?? '',
    ingress_tcp_ports: topology.ingress_tcp_ports ?? '',
    ingress_udp_ports: topology.ingress_udp_ports ?? '',
    egress_tcp_ports: topology.egress_tcp_ports ?? '',
    egress_udp_ports: topology.egress_udp_ports ?? '',
  })
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const hasOverrides = FIELDS.some((f) => topology[f.key] !== null)

  const save = async () => {
    setBusy(true)
    setError(null)
    try {
      const body: UpdateTopologyRequest = {}
      for (const f of FIELDS) {
        const trimmed = values[f.key].trim()
        if (trimmed) body[f.key] = trimmed
      }
      await fetchJson(`${API.topologies}/${topology.id}`, {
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
        {open ? 'hide config' : hasOverrides ? 'config (overridden)' : 'config (defaults)'}
      </button>
      {open && (
        <div className="mt-1 space-y-1 rounded border border-slate-800 bg-slate-950 p-2">
          {FIELDS.map((f) => (
            <label key={f.key} className="flex items-center gap-1.5 text-xs">
              <span className="w-20 shrink-0 text-slate-400">{f.label}</span>
              <input
                value={values[f.key]}
                onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.value }))}
                placeholder={DEFAULTS[f.key]}
                disabled={busy}
                className="w-40 rounded border border-slate-700 bg-slate-900 px-1.5 py-0.5 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none disabled:opacity-50"
              />
            </label>
          ))}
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
