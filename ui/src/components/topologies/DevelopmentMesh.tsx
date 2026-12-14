import { useState } from 'react'
import type { StackGraph } from './TopologyPreview'
import trafficChecks from '../../trafficChecks.json'
import { API, fetchJson } from '../../api/client'
import type { Node, Topology } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'

type CheckState = 'passed' | 'failed' | 'running' | 'stopped'
type BenchmarkRow = {
  paths: Record<string, BenchmarkRow>; phase: string; rate?: number; cps?: number; confirmed_cps?: number | null; complete?: boolean; stable?: boolean; overflow_only?: boolean; assisted?: boolean; normal?: boolean
  warm?: { rps: number; min_window_rps: number }; modes?: string[]; drained: boolean; peak_queue?: number
  reference_active_per_path?: number; min_active?: number; encrypted_networks_sampled?: number
  latency?: { p95_ms: number | null; max_ms: number | null; over_2s?: number; over_1s?: number }
  lifecycle?: { end_s: number; opened: number; retired: number; live: number; mean_pending: number }[]
  skipped?: Record<string, number>; failures?: Record<string, number>
  by_mode?: Record<string, { cycles: number; seconds: number }>
}
export type Report = { fixed?: {mode: string; rate: number}; graph?: StackGraph; run_id?: string; git_ref?: string; commit_sha?: string; action: string; status: CheckState | 'stopping' | ''; checks: Partial<Record<string, CheckState>>; lines: string[]; results: BenchmarkRow[]; failures?: Record<string, string>; run_failure?: string; elapsed_ms?: number; check_order?: string[]; check_elapsed_ms?: Record<string, number> }

function duration(ms: number) {
  if (ms < 1000) return '<1s'
  const seconds = Math.floor(ms / 1000)
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`
}



const states = {
  passed: ['✓', 'Passed', 'text-good'],
  failed: ['×', 'Failed', 'text-bad'],
  running: ['◌', 'Running', 'text-warn'],
  stopping: ['◌', 'Stopping and cleaning up', 'text-warn'],
  stopped: ['—', 'Stopped', 'text-slate-400'],
  pending: ['○', 'Pending', 'text-slate-400'],
  skipped: ['—', 'Not run', 'text-slate-400'],
} as const

function BenchmarkResults({ report }: { report: Report }) {
  const cold = report.results.filter(r => r.phase === 'cold' && r.stable)
  const forced = report.results.filter(r => r.phase === 'cold multiplexed' && r.overflow_only)
  const warm = report.results.filter(r => r.phase === 'warm' && r.complete)
  const cards = [
    { mode: 'cold', label: 'Cold · normal', unit: 'cycles/s', values: cold.filter(r => r.normal && r.confirmed_cps !== null).map(r => r.confirmed_cps ?? r.cps!) },
    { mode: 'multiplexed', label: 'Cold · multiplexed', unit: 'cycles/s', values: forced.map(r => r.cps!) },
    { mode: 'warm', label: 'Warm', unit: 'requests/s', values: warm.map(r => r.warm!.min_window_rps) },
    ...(report.fixed?.mode === 'direct' ? [{ mode: 'direct', label: 'Direct HTTPS · Nullnet stopped', unit: 'requests/s', values: report.results.filter(r => r.phase === 'direct' && r.complete).map(r => r.warm!.min_window_rps) }] : []),
  ].filter(card => !report.fixed || card.mode === report.fixed.mode)
  return <div className="space-y-2">
    {report.status === 'running' && <p role="status" className="text-xs text-slate-400">{report.lines.at(-1)}</p>}
    <p className="text-xs text-slate-400">{report.fixed ? `Fixed offer · ${report.fixed.rate} requests/s` : 'Confirmed sustained throughput'} · 50% same-host / 50% cross-host</p>
    <dl className="grid gap-2 sm:grid-cols-3">{cards.map(({label, unit, values}) =>
      <div key={label} className="rounded border border-slate-800 p-2"><dt>{label}</dt>
        <dd>{values.length ? Math.max(...values).toFixed(2) + ' ' + unit :
          report.status === 'running' ? 'Pending' : 'Unconfirmed'}</dd></div>
    )}</dl>
    {!!report.results.length && <details className="text-xs"><summary>Trials ({report.results.length})</summary>
      <ul>{report.results.map((r,i) => <li key={i} className="py-1">
        <strong>{r.phase} · {r.rate} requests/s ({(r.rate ?? 0) / 2}/path)</strong> · {r.drained ? 'Drained' : 'Incomplete teardown'}
        {Object.entries(r.paths ?? {}).map(([name,p]) => <div key={name}>{name} · {p.modes?.join(', ')}
          {p.cps !== undefined && ' · ' + p.cps.toFixed(2) + ' cycles/s'}
          {r.phase === 'cold' && name === 'Same-host' && p.encrypted_networks_sampled !== undefined &&
            ' · bidirectional edge encryption verified on ' + p.encrypted_networks_sampled + ' sampled networks'}
          {p.latency && p.latency.max_ms !== null && ' · HTTPS p95 ' + p.latency.p95_ms + ' ms · max ' + p.latency.max_ms + ' ms · ' + (p.latency.over_2s !== undefined ? p.latency.over_2s + ' over 2 s' : p.latency.over_1s + ' over 1 s')}
          {p.warm && ' · ' + p.warm.min_window_rps.toFixed(2) + ' requests/s (slowest window)'}
          {r.phase === 'cold multiplexed' && p.min_active !== undefined &&
            ' · minimum active ' + p.min_active + ' (reference ' + r.reference_active_per_path + ')'}
          {p.peak_queue !== undefined && ' · peak queue ' + p.peak_queue}
          {Object.entries({...p.skipped, ...p.failures}).map(([key, n]) => <span key={key}> · {n} {key}</span>)}
          {!!p.lifecycle?.length && <details><summary>Network lifecycle in 20-second windows</summary>
            <table><thead><tr>{['Time', 'Opened', 'Retired', 'Live at end', 'Mean pending'].map(h => <th key={h} className="pr-3">{h}</th>)}</tr></thead>
              <tbody>{p.lifecycle.map(w => <tr key={w.end_s}>{[w.end_s + ' s', w.opened, w.retired, w.live, w.mean_pending].map((v,i) =>
                <td key={i} className="pr-3 tabular-nums">{v}</td>)}</tr>)}</tbody></table>
          </details>}
        </div>)}
      </li>)}</ul>
    </details>}
  </div>
}

export function MeshResults({ report }: { report: Report }) {
  if (!report.status) return null
  const startOrder = new Map(report.check_order?.map((key, index) => [key, index]))
  const orderedChecks = [...trafficChecks].sort(([a], [b]) =>
    (startOrder.get(a) ?? Infinity) - (startOrder.get(b) ?? Infinity))
  const traffic = report.action === 'run'
  const benchmark = report.action === 'benchmark'
  const [symbol, label, color] = states[report.status]
  return <section className="space-y-2 rounded-lg border border-slate-800 p-3">
    <div className="flex items-center justify-between gap-2" role="status">
      <strong>{benchmark ? 'Benchmarks' : traffic ? 'Traffic checks' : 'Installation'}</strong>
      <span className={color}><span aria-hidden="true">{symbol}</span> {benchmark && report.status === 'passed' ? 'Completed' : label}
        {report.elapsed_ms != null && <span className="ml-2 tabular-nums">{duration(report.elapsed_ms)}</span>}
      </span>
    </div>
    {report.run_failure && <p className="break-words text-sm text-bad">{report.run_failure}</p>}
    {benchmark && <BenchmarkResults report={report} />}
    {traffic && <ul className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
      {orderedChecks.map(([key, name, detail]) => {
        const state = report.checks[key] ?? (['failed', 'stopped'].includes(report.status) ? 'skipped' : 'pending')
        const [icon, status, tone] = states[state]
        const elapsed = report.check_elapsed_ms?.[key]
        return <li key={key} className="flex items-center gap-2 rounded border border-slate-800 p-2">
          <span className={`inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-slate-800 text-lg ${tone}`}
            aria-label={status} role="img" title={status}>{icon}</span>
          <div className="min-w-0"><div className="font-medium">{name}</div><div className="text-xs text-slate-400">{detail}</div>
            {state === 'failed' && report.failures?.[key] && <p className="mt-1 break-words text-xs text-bad">{report.failures[key]}</p>}
          </div>
          <span className="ml-auto whitespace-nowrap text-xs tabular-nums text-slate-400">
            {elapsed != null ? duration(elapsed) : state === 'skipped' ? 'Not run' : ''}
          </span>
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
  const udp = (topology.egress_udp_ports ?? '53,123,7946,4789').split(',').map(p => p.trim()).filter(Boolean)
  const missing = ['443', '20449'].filter(p => !ports.includes(p))
  const needsUdp = !udp.includes('20452')

  async function enablePorts() {
    setStarting(true)
    setFailure('')
    try {
      await fetchJson(API.topologies + '/' + topology.id, {
        method: 'PATCH', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ egress_tcp_ports: [...ports, ...missing].join(','), egress_udp_ports: [...new Set([...udp, '20452'])].join(',') }),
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
    <p>Install eight HTTPS services, one TCP service and one UDP service across a Swarm manager and worker. Both nodes call all ten ingress endpoints. Every service sends and receives same-host and cross-host backend calls and sends egress traffic.</p>
    {ready && <SwarmInventory key={data?.status} url={url + '/inventory'} />}
    {!ready && <p>Deploy an encrypted VXLAN topology with exactly two running nodes first.</p>}
    {(missing.length > 0 || needsUdp) && <p>Remote ingress probes need outbound TCP 443 and 20449, and UDP 20452 on the test nodes.{' '}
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
