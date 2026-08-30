import { useState } from 'react'
import { API } from '../../api/client'
import type { BuildDetail, Topology } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'
import { formatDuration, formatTimestamp } from '../../lib/format'
import { StatusBadge } from '../layout/StatusBadge'
import { DeleteBuildButton } from './DeleteBuildButton'

const ACTIVE_BUILD_STATUSES = new Set(['pending', 'building'])

/** Seconds between `started_at` and `finished_at` — or, while still
 * running (`finished_at` is `null`), between `started_at` and now, so an
 * in-progress build/step's duration keeps ticking forward instead of
 * reading `0s` until it finishes. */
function elapsedSeconds(startedAt: number, finishedAt: number | null): number {
  const end = finishedAt ?? Math.floor(Date.now() / 1000)
  return Math.max(0, end - startedAt)
}

/** One build's full record — the GitHub-Actions-style detail the Builds
 * list deliberately omits: every step in `build.steps` (already in
 * execution order) as its own collapsed card, expandable to that step's
 * own captured output. Polls while the build (or any of its steps) is
 * still in flight, same shape as every other live-status view in this
 * app. */
export function BuildDetailPage({
  buildId,
  topologies,
  onBack,
  reloadBuilds,
}: {
  buildId: string
  topologies: Topology[]
  onBack: () => void
  reloadBuilds: () => void
}) {
  const {
    data: build,
    error,
    loading,
    reload,
  } = useFetch<BuildDetail>(`${API.builds}/${buildId}`)
  const [openStepId, setOpenStepId] = useState<string | null>(null)

  useIntervalWhen(
    !!build &&
      (ACTIVE_BUILD_STATUSES.has(build.status) || build.steps.some((s) => s.status === 'running')),
    reload,
    3000,
  )

  // A `Build` row has no `topology_id` of its own (see `db::models::
  // Build`) — it's whichever Topology currently points its
  // `current_build_id` back at this build, if any.
  const topology = topologies.find((t) => t.current_build_id === buildId)

  return (
    <div>
      <div className="mb-2.5 flex items-center gap-1.5 text-xs text-slate-500">
        <button onClick={onBack} className="underline decoration-slate-600 underline-offset-2 hover:text-slate-300">
          Builds
        </button>
        <span>/</span>
        <span className="font-mono">{buildId.slice(0, 8)}</span>
      </div>

      {loading && !build && <p className="text-slate-500">loading…</p>}
      {error && <p className="text-bad">{error}</p>}

      {build && (
        <>
          <div className="mb-4 rounded-xl border border-slate-800 bg-slate-900 p-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2.5">
              <div className="flex flex-wrap items-center gap-2.5">
                <StatusBadge status={build.status} />
                <span className="font-display text-lg font-bold">{build.git_ref}</span>
              </div>
              <DeleteBuildButton
                buildId={buildId}
                onDeleted={() => {
                  onBack()
                  reloadBuilds()
                }}
              />
            </div>
            <dl className="grid grid-cols-2 gap-x-6 gap-y-2.5 border-t border-slate-800 pt-3 text-sm sm:grid-cols-4">
              <div>
                <dt className="text-[11px] uppercase tracking-wide text-slate-500">commit</dt>
                <dd className="font-mono text-slate-200">{build.commit_sha?.slice(0, 12) ?? '—'}</dd>
              </div>
              <div>
                <dt className="text-[11px] uppercase tracking-wide text-slate-500">target topology</dt>
                <dd className={topology ? 'text-slate-200' : 'italic text-slate-500'}>
                  {topology ? topology.name : 'unassigned'}
                </dd>
              </div>
              <div>
                <dt className="text-[11px] uppercase tracking-wide text-slate-500">created</dt>
                <dd className="text-slate-200">{formatTimestamp(build.created_at)}</dd>
              </div>
              <div>
                <dt className="text-[11px] uppercase tracking-wide text-slate-500">duration</dt>
                <dd className="text-slate-200">
                  {formatDuration(
                    elapsedSeconds(
                      build.created_at,
                      ACTIVE_BUILD_STATUSES.has(build.status) ? null : build.updated_at,
                    ),
                  )}
                </dd>
              </div>
            </dl>
            {build.error_message && (
              <p className="mt-3 rounded-lg border border-bad/35 bg-bad/10 px-3 py-2 text-sm text-bad">
                {build.error_message}
              </p>
            )}
          </div>

          <p className="mb-2 pl-0.5 font-display text-xs font-semibold uppercase tracking-wide text-slate-500">
            Steps
          </p>
          {build.steps.length === 0 ? (
            <p className="text-slate-500">no steps recorded yet</p>
          ) : (
            <div className="overflow-hidden rounded-xl border border-slate-800 bg-slate-900">
              {build.steps.map((step, i) => {
                const open = openStepId === step.id
                const isPending = step.status === 'pending'
                // A step still `pending` once the build itself is done
                // was never reached at all (an earlier step failed
                // first, or a cache hit skipped the rest) — "skipped",
                // not "queued". While the build's still going, it just
                // hasn't been reached yet.
                const pendingLabel = ACTIVE_BUILD_STATUSES.has(build.status) ? 'queued' : 'skipped'
                // Displayed as `building` (not the DB's own `running`) so
                // an in-progress step pulses the same amber `StatusBadge`
                // a `building` build itself does, instead of reading as a
                // steady green "done". A pending step gets its own label
                // ("queued"/"skipped", neither a real `StatusBadge` tone)
                // so it reads as a static, unstarted placeholder — not
                // amber-pulsing like the build's own `pending` does.
                const displayStatus = isPending ? pendingLabel : step.status === 'running' ? 'building' : step.status
                return (
                  <div key={step.id} className={i > 0 ? 'border-t border-slate-800' : ''}>
                    <button
                      onClick={() => !isPending && setOpenStepId(open ? null : step.id)}
                      disabled={isPending}
                      className={`flex w-full items-center gap-3 px-4 py-2.5 text-left ${
                        isPending ? 'cursor-default opacity-60' : 'hover:bg-slate-800/40'
                      }`}
                    >
                      <span
                        className={`text-xs text-slate-500 transition-transform ${open ? 'rotate-90' : ''}`}
                      >
                        {isPending ? '' : '▶'}
                      </span>
                      <StatusBadge status={displayStatus} />
                      <span className="flex-1 text-sm">{step.name}</span>
                      <span className="font-mono text-xs text-slate-500 tabular-nums">
                        {isPending || step.started_at === null ? (
                          pendingLabel
                        ) : (
                          <>
                            {formatDuration(elapsedSeconds(step.started_at, step.finished_at))}
                            {step.status === 'running' && '…'}
                          </>
                        )}
                      </span>
                    </button>
                    {open && !isPending && (
                      <div className="px-4 pb-3 pl-10">
                        <pre className="max-h-64 overflow-auto whitespace-pre-wrap rounded-lg border border-slate-800 bg-slate-950 p-3 font-mono text-xs text-slate-400">
                          {step.output || '(no output yet)'}
                        </pre>
                      </div>
                    )}
                  </div>
                )
              })}
            </div>
          )}
        </>
      )}
    </div>
  )
}
