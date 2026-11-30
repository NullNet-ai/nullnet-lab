import type { Backend, Build, Node, Stack, Topology } from '../../api/types'
import { Block } from '../layout/Block'
import { StatusBadge } from '../layout/StatusBadge'
import { StacksPanel } from '../stacks/StacksPanel'
import { DevelopmentMesh } from './DevelopmentMesh'
import { DeleteTopologyButton } from './DeleteTopologyButton'
import { DeployTopologyButton } from './DeployTopologyButton'
import { RenameTopologyForm } from './RenameTopologyForm'
import { TopologyBuildPanel } from './TopologyBuildPanel'
import { TopologyConfigForm } from './TopologyConfigForm'
import { TopologyDeployStatusCell } from './TopologyDeployStatusCell'
import { TopologyLogsPanel } from './TopologyLogsPanel'
import { TopologyNodesPanel } from './TopologyNodesPanel'

/** Everything Phase 7 bolted onto the flat Topologies table as bare
 * controls, given an actual page: rename, nodes, build, config overrides,
 * deploy, delete. One Topology's whole lifecycle in one place instead of
 * five different table columns. */
export function TopologyDetailPage({
  topology,
  nodes,
  builds,
  backends,
  stacks,
  onBack,
  onChanged,
  onDeleted,
}: {
  topology: Topology
  nodes: Node[]
  builds: Build[]
  backends: Backend[]
  stacks: Stack[]
  onBack: () => void
  onChanged: () => void
  onDeleted: () => void
}) {
  return (
    <div>
      <div className="mb-2.5 flex items-center gap-1.5 text-xs text-slate-500">
        <button onClick={onBack} className="underline decoration-slate-600 underline-offset-2 hover:text-slate-300">
          Topologies
        </button>
        <span>/</span>
        <span>{topology.name}</span>
      </div>

      <div className="mb-6 flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <RenameTopologyForm topology={topology} onChanged={onChanged} />
          <StatusBadge status={topology.deploy_status ?? 'new'} />
        </div>
        <div className="flex items-center gap-2">
          {topology.current_build_id && <DeployTopologyButton topology={topology} onChanged={onChanged} />}
          <DeleteTopologyButton topologyId={topology.id} onDeleted={onDeleted} />
        </div>
      </div>

      <Block title="Nodes" aside={<span className="text-xs text-slate-500">exactly one server + one proxy required</span>}>
        <TopologyNodesPanel topology={topology} nodes={nodes} backends={backends} onChanged={onChanged} />
      </Block>

      <Block title="Logs" aside={<span className="text-xs text-slate-500">live journalctl tail per node/service</span>}>
        <TopologyLogsPanel topology={topology} nodes={nodes} />
      </Block>

      <Block title="Compose stacks" aside={<span className="text-xs text-slate-500">docker-compose workloads, pinned to a node</span>}>
        <StacksPanel topology={topology} stacks={stacks} nodes={nodes} onChanged={onChanged} />
      </Block>

      <Block title="Development mesh · Swarm stack">
        <DevelopmentMesh key={topology.id} topology={topology} nodes={nodes} onChanged={onChanged} />
      </Block>

      <Block title="Build">
        <TopologyBuildPanel topology={topology} builds={builds} onChanged={onChanged} />
      </Block>

      <Block title="Config overrides">
        <TopologyConfigForm topology={topology} onChanged={onChanged} />
      </Block>

      <Block title="Deploy log">
        <TopologyDeployStatusCell topology={topology} />
      </Block>
    </div>
  )
}
