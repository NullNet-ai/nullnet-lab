import type { Build, Topology } from '../../../api/types'
import { StatusBadge } from '../../layout/StatusBadge'
import { DeployTopologyButton } from '../DeployTopologyButton'
import { TopologyBuildPanel } from '../TopologyBuildPanel'
import { TopologyDeployStatusCell } from '../TopologyDeployStatusCell'

/** Step 4, the wizard's last: build (or point at an existing successful
 * build), then deploy it — reuses exactly the panels `TopologyDetailPage`
 * already has for this, since a topology fresh out of the wizard has no
 * different build/deploy lifecycle than one edited later. Live status
 * needs no polling of its own here either, same as those panels elsewhere —
 * `App`'s shared poll already refreshes `topologies`/`builds` while either
 * is still in flight, and that flows down through props same as anywhere
 * else. `onFinish` hands off to the normal detail page once there's
 * nothing left the wizard adds over it — deploying isn't required to
 * finish, since an operator may want to walk away and deploy later from
 * there instead. */
export function WizardStepDeploy({
  topology,
  builds,
  reloadTopologies,
  reloadBuilds,
  onFinish,
}: {
  topology: Topology
  builds: Build[]
  reloadTopologies: () => void
  reloadBuilds: () => void
  onFinish: () => void
}) {
  const onChanged = () => {
    reloadTopologies()
    reloadBuilds()
  }
  const currentBuild = builds.find((b) => b.id === topology.current_build_id)
  const readyToDeploy = currentBuild?.status === 'success'

  return (
    <div className="space-y-5">
      <p className="text-sm text-slate-400">
        Build nullnet (or point at an existing successful build), then deploy it to this topology's
        nodes — the server first, then the proxy and every client.
      </p>

      <div>
        <p className="mb-1.5 text-sm text-slate-400">build</p>
        <TopologyBuildPanel topology={topology} builds={builds} onChanged={onChanged} />
      </div>

      <div>
        <p className="mb-1.5 text-sm text-slate-400">deploy</p>
        {!readyToDeploy ? (
          <p className="text-sm text-slate-500">
            {currentBuild ? <StatusBadge status={currentBuild.status} /> : 'pick or trigger a build above first.'}
          </p>
        ) : (
          <DeployTopologyButton topology={topology} onChanged={onChanged} />
        )}
        <div className="mt-2">
          <TopologyDeployStatusCell topology={topology} />
        </div>
      </div>

      <div className="flex items-center gap-3 border-t border-slate-800 pt-4">
        <button
          onClick={onFinish}
          className="rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105"
        >
          {topology.deploy_status === 'success' ? 'done — view topology →' : 'finish later — view topology →'}
        </button>
      </div>
    </div>
  )
}
