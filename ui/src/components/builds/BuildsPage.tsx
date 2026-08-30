import { useState } from 'react'
import type { Build, Topology } from '../../api/types'
import { formatTimestamp } from '../../lib/format'
import { Block } from '../layout/Block'
import { Card } from '../layout/Card'
import { PageHeader } from '../layout/PageHeader'
import { StatusBadge } from '../layout/StatusBadge'
import { CreateBuildForm } from './CreateBuildForm'

/** Full build history across every Topology, plus a way to start a new one
 * from here directly instead of only from that Topology's own page
 * (`TopologyBuildPanel`'s `TriggerBuildForm`) — with an optional Topology
 * picker up front: pick one to build for it directly (same call
 * `TriggerBuildForm` makes), or leave it unassigned to just build ahead of
 * time and assign it to a Topology later. Reselecting an existing build
 * for a Topology still only happens on that Topology's own page.
 *
 * Jenkins-style, deliberately shallow: newest first, status/ref/commit/age
 * only — no log or error text inline (that clutters a list meant to be
 * scanned, not read). Click a row to open its full record
 * (`BuildDetailPage`), where the actual detail — steps, timing, captured
 * output — lives. */
export function BuildsPage({
  builds,
  buildsError,
  buildsLoading,
  reloadBuilds,
  topologies,
  onOpen,
}: {
  builds: Build[] | null
  buildsError: string | null
  buildsLoading: boolean
  reloadBuilds: () => void
  topologies: Topology[]
  onOpen: (buildId: string) => void
}) {
  const [adding, setAdding] = useState(false)

  return (
    <div>
      <PageHeader
        title="Builds"
        subtitle="Full build history across every topology, newest first."
        action={
          !adding && (
            <button
              onClick={() => setAdding(true)}
              className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105"
            >
              + New build
            </button>
          )
        }
      />

      {adding && (
        <div className="mb-4">
          <Card>
            <CreateBuildForm
              topologies={topologies}
              onCancel={() => setAdding(false)}
              onCreated={() => {
                setAdding(false)
                reloadBuilds()
              }}
            />
          </Card>
        </div>
      )}

      <Block title="History">
        {buildsLoading && <p className="text-slate-500">loading…</p>}
        {buildsError && <p className="text-bad">{buildsError}</p>}
        {!buildsLoading && !buildsError && builds && (
          builds.length === 0 ? (
            <p className="text-slate-500">no builds started yet</p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-sm">
                <thead className="text-xs text-slate-500">
                  <tr>
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">status</th>
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">git ref</th>
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">commit</th>
                    <th className="border-b border-slate-800 pb-2 font-medium">created</th>
                  </tr>
                </thead>
                <tbody>
                  {builds.map((b) => (
                    <tr
                      key={b.id}
                      onClick={() => onOpen(b.id)}
                      className="cursor-pointer border-b border-slate-900 last:border-0 hover:bg-slate-800/40"
                    >
                      <td className="py-2 pr-4">
                        <StatusBadge status={b.status} />
                      </td>
                      <td className="py-2 pr-4 font-medium">{b.git_ref}</td>
                      <td className="py-2 pr-4 font-mono text-xs">
                        {b.commit_sha?.slice(0, 12) ?? <span className="text-slate-600">—</span>}
                      </td>
                      <td className="py-2 text-slate-400">{formatTimestamp(b.created_at)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )
        )}
      </Block>
    </div>
  )
}
