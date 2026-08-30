import { useEffect, useState } from 'react'
import { API, fetchJson } from '../../../api/client'
import type { CheckReachabilityRequest, CheckReachabilityResponse, Node, ReachabilityPair } from '../../../api/types'

/** Step 2: SSHes into each node picked in step 1 and checks it can reach
 * every other one directly (see `deploy::reachability` for how) — a real
 * prerequisite for nullnet's own traffic (proxy <-> server, every client
 * <-> server) that no single node's own "up" status can prove. Runs
 * automatically on mount; `re-check` re-runs it after fixing whatever a
 * failure pointed at (a backend firewall rule, wrong VLAN, ...) by bumping
 * `tick`, same "state only ever set inside then/catch/finally, never
 * synchronously in the effect body" shape `useFetch` uses elsewhere.
 * Failures don't hard-block — an operator who's already sure of their
 * network can continue anyway, with the risk stated plainly. */
export function WizardStepReachability({ nodes, onNext }: { nodes: Node[]; onNext: () => void }) {
  const [pairs, setPairs] = useState<ReachabilityPair[] | null>(null)
  const [checking, setChecking] = useState(nodes.length >= 2)
  const [error, setError] = useState<string | null>(null)
  const [tick, setTick] = useState(0)

  const nodeName = (id: string) => nodes.find((n) => n.id === id)?.name ?? id

  useEffect(() => {
    if (nodes.length < 2) return
    let cancelled = false
    const body: CheckReachabilityRequest = { node_ids: nodes.map((n) => n.id) }
    fetchJson<CheckReachabilityResponse>(API.checkReachability, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    })
      .then((res) => {
        if (!cancelled) {
          setPairs(res.pairs)
          setError(null)
        }
      })
      .catch((e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e))
      })
      .finally(() => {
        if (!cancelled) setChecking(false)
      })
    return () => {
      cancelled = true
    }
    // Fixed node selection for this step's whole lifetime — only `tick`
    // (bumped by the re-check button) should ever re-run this.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tick])

  const rerun = () => {
    setChecking(true)
    setTick((t) => t + 1)
  }

  const failedCount = pairs?.filter((p) => !p.ok).length ?? 0

  return (
    <div className="space-y-4">
      <p className="text-sm text-slate-400">
        Checking that each selected node can open a connection to every other one — nullnet needs the
        server, proxy, and every client to reach each other directly.
      </p>

      {nodes.length < 2 ? (
        <p className="text-sm text-slate-500">only one node selected — nothing to check against.</p>
      ) : checking && !pairs ? (
        <p className="text-slate-500">checking…</p>
      ) : error ? (
        <p className="text-bad">{error}</p>
      ) : (
        pairs && (
          <div className="overflow-hidden rounded-lg border border-slate-800">
            {pairs.map((p) => (
              <div
                key={`${p.from_node_id}-${p.to_node_id}`}
                className="flex flex-wrap items-center gap-2 border-b border-slate-800 px-3 py-2 text-sm last:border-0"
              >
                <span className={p.ok ? 'text-good' : 'text-bad'}>{p.ok ? '✓' : '✗'}</span>
                <span className="text-slate-200">{nodeName(p.from_node_id)}</span>
                <span className="text-slate-600">→</span>
                <span className="text-slate-200">{nodeName(p.to_node_id)}</span>
                {p.error && <span className="text-xs text-bad sm:ml-auto">{p.error}</span>}
              </div>
            ))}
          </div>
        )
      )}

      {failedCount > 0 && (
        <p className="text-sm text-warn">
          {failedCount} of {pairs?.length ?? 0} check(s) failed — deploying anyway will likely leave
          nullnet unable to connect those nodes together.
        </p>
      )}

      <div className="flex items-center gap-3 pt-1">
        <button
          onClick={rerun}
          disabled={checking || nodes.length < 2}
          className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          {checking ? 'checking…' : 're-check'}
        </button>
        <button
          onClick={onNext}
          disabled={checking}
          className="rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {failedCount > 0 ? 'continue anyway →' : 'next: assign roles →'}
        </button>
      </div>
    </div>
  )
}
