import type { Build } from '../../api/types'
import { formatTimestamp } from '../../lib/format'
import { Block } from '../layout/Block'
import { PageHeader } from '../layout/PageHeader'
import { BuildStatusCell } from './BuildStatusCell'

/** Full build history across every Topology — reselecting one for a
 * particular Topology happens on that Topology's own page
 * (`TopologyBuildPanel`); this is just the flat record of what's been
 * built. */
export function BuildsPage({
  builds,
  buildsError,
  buildsLoading,
}: {
  builds: Build[] | null
  buildsError: string | null
  buildsLoading: boolean
}) {
  return (
    <div>
      <PageHeader title="Builds" subtitle="Full build history across every topology." />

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
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">git ref</th>
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">commit</th>
                    <th className="border-b border-slate-800 pb-2 pr-4 font-medium">status</th>
                    <th className="border-b border-slate-800 pb-2 font-medium">created</th>
                  </tr>
                </thead>
                <tbody>
                  {builds.map((b) => (
                    <tr key={b.id} className="border-b border-slate-900 last:border-0">
                      <td className="py-2 pr-4">{b.git_ref}</td>
                      <td className="py-2 pr-4 font-mono text-xs">
                        {b.commit_sha?.slice(0, 12) ?? <span className="text-slate-600">—</span>}
                      </td>
                      <td className="py-2 pr-4">
                        <BuildStatusCell build={b} />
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
