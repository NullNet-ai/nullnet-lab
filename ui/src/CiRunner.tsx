import { TopologyPreview } from './components/topologies/TopologyPreview'
import { CiSettings } from './CiSettings'
import { useState } from 'react'
import { fetchJson } from './api/client'
import { GitRefSelect } from './components/builds/GitRefSelect'
import { MeshResults, type Report } from './components/topologies/DevelopmentMesh'
import { useFetch } from './hooks/useFetch'
import { useIntervalWhen } from './hooks/useIntervalWhen'

type Node = { name: string; ip: string | null; status: string; server: boolean; proxy: boolean }

export default function CiRunner() {
  const [mode, setMode] = useState("auto")
  const [rate, setRate] = useState("")
  const target = Number(rate)
  const httpsMode = mode === "warm" || mode === "direct"
  const validRate = Number.isSafeInteger(target) && target >= 2 && target % 2 === 0 && target <= (httpsMode ? 4294967294 : 1092)
  const [settings, setSettings] = useState(false)
  const [choice, setRef] = useState<string | null>(null)
  const [submitting, setSubmitting] = useState(false)
  const [failure, setFailure] = useState('')
  const { data, error, reload } = useFetch<{ nodes: Node[]; report: Report }>('/api/ci')
  useIntervalWhen(true, reload, 2500)
  const stopping = data?.report.status === 'stopping'
  const running = data?.report.status === 'running' || stopping
  const ref = (running ? data?.report.git_ref : choice) ?? data?.report.git_ref ?? 'main'
  const busy = submitting || running
  const ready = data?.nodes.length === 2 && data.nodes.every(n => n.status === 'occupied' && n.ip)

  async function start(action: 'run' | 'benchmark') {
    setSubmitting(true)
    setFailure('')
    try {
      await fetchJson('/api/ci/' + action, {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ git_ref: ref.trim(), fixed: action === "benchmark" && mode !== "auto" ? {mode, rate: target} : undefined }),
      })
      reload()
    } catch (err) {
      setFailure(err instanceof Error ? err.message : String(err))
    } finally {
      setSubmitting(false)
    }
  }

  async function stop() {
    if (!data?.report.run_id) return
    setSubmitting(true)
    setFailure('')
    try {
      await fetchJson('/api/ci/runs/' + data.report.run_id + '/stop', {method: 'POST'})
      reload()
    } catch (err) {
      setFailure(err instanceof Error ? err.message : String(err))
    } finally {
      setSubmitting(false)
    }
  }

  return <main className="mx-auto min-h-screen max-w-3xl space-y-6 px-6 py-10 text-slate-100">
    <header className="flex items-center justify-between"><h1 className="font-display text-3xl font-semibold">Nullnet E2E tests</h1>
      {!settings && ready && <button disabled={busy} onClick={() => setSettings(true)} className="text-sm underline disabled:opacity-50">Settings</button>}
    </header>
    {data && (settings || !ready) ? <CiSettings server={data.nodes.find(n => n.server)?.ip ?? ''}
      worker={data.nodes.find(n => !n.server)?.ip ?? ''} onBack={ready ? () => setSettings(false) : undefined}
      onSaved={() => {setSettings(false); reload()}} /> : <>
    <section aria-label="Run configuration" className="space-y-5 rounded-lg border border-slate-700 bg-slate-900 p-5">
      <label className="flex flex-col items-start gap-2 text-sm font-semibold">Branch, tag or commit
        {running ? <input readOnly value={ref} className="rounded-md border border-slate-600 bg-slate-950 px-3 py-2 font-mono" /> :
        <GitRefSelect value={ref} onChange={setRef} disabled={busy}
          className="w-full rounded-md border border-slate-600 bg-slate-950 px-3 py-2 font-mono text-sm" />}
      </label>
      <div><h2 className="mb-1 text-sm font-semibold">Workload nodes</h2>
        {data?.nodes.map(n => <div key={n.name} className="flex flex-wrap gap-x-3 py-1 text-sm">
          <span>{n.name}</span><span className="font-mono text-slate-300">{n.ip ?? 'Awaiting address'}</span>
          <span className="text-slate-400">{[n.server && 'server', n.proxy && 'proxy', 'client'].filter(Boolean).join(' · ')}</span>
        </div>)}
        {data && !ready && <p className="text-warn">The preset needs two assigned nodes with IP addresses.</p>}
      </div>
      <fieldset disabled={busy} className="flex flex-wrap items-end gap-3 text-sm">
        <label>Benchmark mode<select className="block rounded border border-slate-600 bg-slate-950 p-2" value={mode} onChange={e => setMode(e.target.value)}>
          <option value="auto">All · automatic scouting</option>
          <option value="cold">Cold · dedicated</option><option value="multiplexed">Cold · multiplexed</option><option value="warm">Warm HTTPS</option>
          <option value="direct">Direct HTTPS · Nullnet stopped</option>
        </select></label>
        {mode !== 'auto' && <label>Combined requests/s · 50% per path
          <input className="block rounded border border-slate-600 bg-slate-950 p-2" type="number" min={2} step={2} max={httpsMode ? 4294967294 : 1092}
            placeholder="Even rate" value={rate} onChange={e => setRate(e.target.value)}/>
        </label>}
        {mode !== 'auto' && rate && !validRate && <span className="text-warn">Enter an even combined rate of 2{!httpsMode && ' to 1092'}{httpsMode && ' or more'}.</span>}
      </fieldset>
      <div className="flex flex-wrap gap-3">
        <button disabled={!ready || busy || !!error || !ref.trim()} onClick={() => start('run')}
          className="rounded-md bg-accent px-4 py-2 font-medium text-slate-950 disabled:opacity-50">Run checks</button>
        <button disabled={!ready || busy || !!error || !ref.trim() || (mode !== 'auto' && !validRate)} onClick={() => start('benchmark')}
          className="rounded-md border border-slate-500 px-4 py-2 font-medium disabled:opacity-50">Run benchmarks</button>
        {running && <button disabled={submitting || stopping} onClick={stop}
          className="rounded-md border border-red-400 px-4 py-2 font-medium text-red-300 disabled:opacity-50">{stopping ? 'Stopping…' : 'Stop run'}</button>}
      </div>
    </section></>}
    {(failure || error) && <p role="alert" className="text-bad">{failure || error}</p>}
    {ready && !settings && !data?.report.status && <TopologyPreview running={false} idle/>}
    {data?.report.status && <section className="space-y-2">
      <p className="font-mono text-sm text-slate-300">{data.report.git_ref} {data.report.commit_sha?.slice(0, 12)}</p>
      {data.report.status === 'running' && data.report.action !== 'benchmark' &&
        <p role="status">{data.report.lines.at(-1)}</p>}
      {['run', 'benchmark'].includes(data.report.action) &&
        <TopologyPreview key={data.report.run_id} graph={data.report.graph} running={!!running}/>}
      <MeshResults report={data.report}/>
    </section>}
  </main>
}
