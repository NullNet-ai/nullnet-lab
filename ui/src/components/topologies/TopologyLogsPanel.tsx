import type { Node, Topology } from '../../api/types'
import { NodeLogsCard } from '../nodes/NodeLogsCard'

/** The Logs block on `TopologyDetailPage` — one `NodeLogsCard` per node
 * currently assigned to this Topology, same "filter the flat list"
 * pattern `TopologyNodesPanel`/`StacksPanel` already use. */
export function TopologyLogsPanel({ topology, nodes }: { topology: Topology; nodes: Node[] }) {
  const ownNodes = nodes.filter((n) => n.topology_id === topology.id)

  if (ownNodes.length === 0) {
    return <p className="text-sm text-slate-500">— no nodes assigned yet —</p>
  }

  return (
    <div className="space-y-3">
      {ownNodes.map((node) => (
        <NodeLogsCard key={node.id} node={node} />
      ))}
    </div>
  )
}
