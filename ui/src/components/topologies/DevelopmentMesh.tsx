import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Node, Topology } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'

type CheckState = 'passed' | 'failed' | 'running'
type BenchmarkRow = {
  paths: Record<string, BenchmarkRow>; phase: string; rate?: number; cps?: number; complete?: boolean; stable?: boolean; overflow_only?: boolean; assisted?: boolean; normal?: boolean
  warm?: { rps: number; min_window_rps: number }; modes?: string[]; drained: boolean; peak_queue?: number
  reference_active_per_path?: number; min_active?: number
  skipped?: Record<string, number>; failures?: Record<string, number>
  by_mode?: Record<string, { cycles: number; seconds: number }>
}
type Report = { action: string; status: CheckState | ''; checks: Partial<Record<string, CheckState>>; lines: string[]; results: BenchmarkRow[] }

const trafficChecks = [
  ['setup', 'Readiness', 'Services & probe setup'],
  ['baseline', 'Clean start', 'No pending mesh networks'],
  ['local', 'Same-host probes', 'Ingress · chains · egress'],
  ['remote', 'Cross-host probes', 'Ingress · chains · egress'],
  ['encryption', 'Cross-host ESP', 'Both nodes · both directions'],
  ['vxlan', 'Cross-host VXLAN', 'TX & RX per tunnel'],
  ['macsec', 'Backend MACsec', 'Same-host dependencies'],
  ['egress_macsec', 'Egress MACsec', 'Local task to local proxy'],
  ['ingress_macsec', 'Ingress MACsec', 'Local proxy to local task'],
  ['closed_ingress', 'Ingress teardown', 'Session history'],
  ['closed_backend', 'Backend teardown', 'Session history'],
  ['closed_egress', 'Egress teardown', 'Session history'],
  ['teardown', 'Idle recovery', 'Both nodes · all mesh networks'],
  ['restart_manager', 'Manager client restart', 'Cleanup & traffic replay'],
  ['restart_worker', 'Worker client restart', 'Cleanup & traffic replay'],
  ['restart_proxy', 'Proxy restart', 'Cleanup & traffic replay'],
  ['restart_server', 'Server restart', 'Cleanup & traffic replay'],
  ['sessions', 'Nullnet sessions', 'Ingress · backend · egress'],
] as const

const states = {
  passed: ['✓', 'Passed', 'text-good'],
  failed: ['×', 'Failed', 'text-bad'],
  running: ['◌', 'Running', 'text-warn'],
  pending: ['○', 'Pending', 'text-slate-400'],
  skipped: ['—', 'Not run', 'text-slate-400'],
} as const

function BenchmarkResults({ report }: { report: Report }) {
  const cold = report.results.filter(r => r.phase === 'cold' && r.stable)
  const forced = report.results.filter(r => r.phase === 'cold multiplexed' && r.overflow_only)
  const warm = report.results.filter(r => r.phase === 'warm' && r.complete)
  const cards = [
    { label: 'Cold · normal', unit: 'cycles/s', values: cold.filter(r => r.normal).map(r => r.cps!) },
    { label: 'Cold · multiplexed', unit: 'cycles/s', values: forced.map(r => r.cps!) },
    { label: 'Warm', unit: 'requests/s', values: warm.map(r => r.warm!.min_window_rps) },
  ]
  return <div className="space-y-2">
    {report.status === 'running' && <p role="status" className="text-xs text-slate-400">{report.lines.at(-1)}</p>}
    <p className="text-xs text-slate-400">Combined ingress · 50% same-host / 50% cross-host</p>
    <dl className="grid gap-2 sm:grid-cols-3">{cards.map(({label, unit, values}) =>
      <div key={label} className="rounded border border-slate-800 p-2"><dt>{label}</dt>
        <dd>{values.length ? Math.max(...values).toFixed(2) + ' ' + unit :
          report.status === 'running' ? 'Pending' : 'Unconfirmed'}</dd></div>
    )}</dl>
    {!!report.results.length && <details className="text-xs"><summary>Trials ({report.results.length})</summary>
      <ul>{report.results.map((r,i) => <li key={i} className="py-1">
        <strong>{r.phase} · {r.rate} requests/s</strong> · {r.drained ? 'Drained' : 'Incomplete teardown'}
        {Object.entries(r.paths ?? {}).map(([name,p]) => <div key={name}>{name} · {p.modes?.join(', ')}
          {p.cps !== undefined && ' · ' + p.cps.toFixed(2) + ' cycles/s'}
          {p.warm && ' · ' + p.warm.rps.toFixed(2) + ' requests/s'}
          {r.phase === 'cold multiplexed' && p.min_active !== undefined &&
            ' · minimum active ' + p.min_active + ' (reference ' + r.reference_active_per_path + ')'}
          {p.peak_queue !== undefined && ' · peak queue ' + p.peak_queue}
          {Object.entries({...p.skipped, ...p.failures}).map(([key, n]) => <span key={key}> · {n} {key}</span>)}
        </div>)}
      </li>)}</ul>
    </details>}
  </div>
}

function MeshResults({ report }: { report: Report }) {
  if (!report.status) return null
  const traffic = report.action === 'run'
  const benchmark = report.action === 'benchmark'
  const [symbol, label, color] = states[report.status]
  return <section className="space-y-2 rounded-lg border border-slate-800 p-3">
    <div className="flex items-center justify-between gap-2" role="status">
      <strong>{benchmark ? 'Benchmarks' : traffic ? 'Traffic checks' : 'Installation'}</strong>
      <span className={color}><span aria-hidden="true">{symbol}</span> {label}</span>
    </div>
    {benchmark && <BenchmarkResults report={report} />}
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

  async function start(action: 'install' | 'run' | 'benchmark') {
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
    <p className="text-xs text-slate-400">Traffic checks restart the two Nullnet clients, proxy and server on these lab nodes.</p>
    <div className="flex gap-2">
      {(['install', 'run', 'benchmark'] as const).map(action => <button key={action}
        disabled={!ready || starting || running} onClick={() => start(action)}
        className="rounded border border-slate-700 px-2 py-1 hover:border-slate-500 disabled:opacity-50">
        {action === 'install' ? 'Install development mesh' : action === 'benchmark' ? 'Run benchmarks' : 'Run traffic checks'}
      </button>)}
    </div>
    {(failure || error) && <p className="text-bad">{failure || error}</p>}
    {data && <MeshResults report={data} />}
  </div>
}
