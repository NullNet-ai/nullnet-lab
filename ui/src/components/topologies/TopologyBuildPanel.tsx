import type { Build, Topology } from '../../api/types'
import { SelectTopologyBuildForm } from './SelectTopologyBuildForm'
import { TriggerBuildForm } from './TriggerBuildForm'

/** The Build block on `TopologyDetailPage`: what's currently pointed at,
 * a way to point at any other **Success** build instead
 * (`SelectTopologyBuildForm`), and a way to build a brand new one
 * (`TriggerBuildForm`) — the two write paths Phase 6/7 added, now next to
 * each other instead of stacked in one flattened table column. */
export function TopologyBuildPanel({
  topology,
  builds,
  onChanged,
}: {
  topology: Topology
  builds: Build[]
  onChanged: () => void
}) {
  const current = builds.find((b) => b.id === topology.current_build_id)

  return (
    <div className="space-y-3 text-sm">
      <div className="text-slate-400">
        current:{' '}
        {current ? (
          <span className="font-mono text-slate-200">
            {current.git_ref} @ {current.commit_sha?.slice(0, 12) ?? current.id.slice(0, 8)}
          </span>
        ) : (
          <span className="text-slate-600">— none —</span>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <SelectTopologyBuildForm topology={topology} builds={builds} onChanged={onChanged} />
        <TriggerBuildForm topology={topology} onChanged={onChanged} />
      </div>
    </div>
  )
}
