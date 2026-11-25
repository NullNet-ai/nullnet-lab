import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Node, Topology } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'

type CheckState = 'passed' | 'failed' | 'running'
type Report = { action: string; status: CheckState | ''; checks: Partial<Record<string, CheckState>>; lines: string[] }

const trafficChecks = [
  ['setup', 'Readiness', 'Services & probe setup'],
  ['local', 'Same-host probes', 'Ingress · chains · egress'],
  ['remote', 'Cross-host probes', 'Ingress · chains · egress'],
  ['encryption', 'Cross-host ESP', 'Both nodes · both directions'],
  ['vxlan', 'Cross-host VXLAN', 'TX & RX per tunnel'],
  ['macsec', 'Backend MACsec', 'Same-host dependencies'],
  ['egress_macsec', 'Egress MACsec', 'Local task to local proxy'],
  ['ingress_macsec', 'Ingress MACsec', 'Local proxy to local task'],
  ['sessions', 'Nullnet sessions', 'Ingress · backend · egress'],
] as const

const states = {
  passed: ['✓', 'Passed', 'text-good'],
  failed: ['×', 'Failed', 'text-bad'],
  running: ['◌', 'Running', 'text-warn'],
  pending: ['○', 'Pending', 'text-slate-400'],
  skipped: ['—', 'Not run', 'text-slate-400'],
} as const

function MeshResults({ report }: { report: Report }) {
  if (!report.status) return null
  const traffic = report.action === 'run'
  const [symbol, label, color] = states[report.status]
  return <section className="space-y-2 rounded-lg border border-slate-800 p-3">
    <div className="flex items-center justify-between gap-2" role="status">
      <strong>{traffic ? 'Traffic checks' : 'Installation'}</strong>
      <span className={color}><span aria-hidden="true">{symbol}</span> {label}</span>
    </div>
    {traffic && <ul className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
      {trafficChecks.map(([key, name, detail]) => {
        const state = report.checks[key] ?? (report.status === 'failed' ? 'skipped' : 'pending')
        const [icon, status, tone] = states[state]
        return <li key={key} className="flex items-center gap-2 rounded border border-slate-800 p-2">
          <span className={`inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-slate-800 text-lg ${tone}`}
            aria-label={status} role="img" title={status}>{icon}</span>
          <div><div className="font-medium">{name}</div><div className="text-xs text-slate-400">{detail}</div></div>
        </li>
      })}
    </ul>}
    <details><summary className="cursor-pointer text-xs text-slate-400">Run log</summary>
      <pre className="mt-1 max-h-72 overflow-auto whitespace-pre-wrap text-xs">{report.lines.join('\n')}</pre>
    </details>
  </section>
}

function SwarmInventory({ url }: { url: string }) {
  const { data, error, reload } = useFetch<{ stack: string; services: [string, string][] }>(url)
  return <div className="rounded border border-slate-800 p-2">
    <div className="flex items-center gap-3"><strong>Swarm services</strong>
      <button className="text-xs underline" onClick={reload}>Refresh</button>
    </div>
    {error ? <p className="text-bad">Inventory unavailable · {error}</p>
      : !data ? <p>Reading Swarm inventory…</p>
      : data.services.length === 0 ? <p>No development mesh installed.</p>
      : <details><summary>{data.stack} · {data.services.length} services</summary>
          <ul>{data.services.map(([name, replicas]) => <li key={name}>{name} · {replicas} replicas</li>)}</ul>
        </details>}
  </div>
}

export function DevelopmentMesh({ topology, nodes, onChanged }: { topology: Topology; nodes: Node[]; onChanged: () => void }) {
  const url = `${API.topologies}/${topology.id}/development-mesh`
  const { data, error, reload } = useFetch<Report>(url)
  const [starting, setStarting] = useState(false)
  const [failure, setFailure] = useState('')
  const running = data?.status === 'running'
  useIntervalWhen(running, reload, 2000)
  const ready = nodes.filter(n => n.topology_id === topology.id && n.status === 'occupied').length === 2

  const ports = (topology.egress_tcp_ports ?? '80,443,2377,7946').split(',').map(p => p.trim()).filter(Boolean)
  const missing = Array.from({ length: 10 }, (_, i) => String(20443 + i)).filter(p => !ports.includes(p))

  async function enablePorts() {
    setStarting(true)
    setFailure('')
    try {
      await fetchJson(API.topologies + '/' + topology.id, {
        method: 'PATCH', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ egress_tcp_ports: [...ports, ...missing].join(',') }),
      })
      onChanged()
    } catch (err) {
      setFailure(err instanceof Error ? err.message : String(err))
    } finally {
      setStarting(false)
    }
  }

  async function start(action: 'install' | 'run') {
    setStarting(true)
    setFailure('')
    try {
      await fetchJson(url + '/' + action, { method: 'POST' })
      reload()
    } catch (err) {
      setFailure(err instanceof Error ? err.message : String(err))
    } finally {
      setStarting(false)
    }
  }

  return <div className="space-y-2 text-sm">
    <p>Install ten HTTPS services across a Swarm manager and worker. Both nodes call all ten ingress endpoints. Every service sends and receives same-host and cross-host backend calls and sends egress traffic.</p>
    {ready && <SwarmInventory key={data?.status} url={url + '/inventory'} />}
    {!ready && <p>Deploy an encrypted VXLAN topology with exactly two running nodes first.</p>}
    {missing.length > 0 && <p>Remote ingress probes need outbound TCP 20443–20452 on the test nodes.{' '}
      <button className="underline" disabled={starting || running} onClick={enablePorts}>Add probe ports to topology config</button>
    </p>}
    <p>Deploy after changing the firewall configuration.</p>
    <div className="flex gap-2">
      {(['install', 'run'] as const).map(action => <button key={action}
        disabled={!ready || starting || running} onClick={() => start(action)}
        className="rounded border border-slate-700 px-2 py-1 hover:border-slate-500 disabled:opacity-50">
        {action === 'install' ? 'Install development mesh' : 'Run traffic checks'}
      </button>)}
    </div>
    {(failure || error) && <p className="text-bad">{failure || error}</p>}
    {data && <MeshResults report={data} />}
  </div>
}
