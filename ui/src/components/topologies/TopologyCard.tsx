import type { Build, Node, Topology } from '../../api/types'
import { StatusBadge } from '../layout/StatusBadge'

const STRIPE_CLASSES: Record<string, string> = {
  success: 'border-l-good',
  deploying: 'border-l-warn',
  failed: 'border-l-bad',
  none: 'border-l-slate-700',
}

/** One Topology in the landing grid — status stripe down the left edge
 * (deploy state), node count, server/proxy role-coverage chips so a
 * Topology that's missing a role is visible before it's even opened, and
 * the build it's currently pointed at. Click opens `TopologyDetailPage`. */
export function TopologyCard({
  topology,
  nodes,
  builds,
  onOpen,
}: {
  topology: Topology
  nodes: Node[]
  builds: Build[]
  onOpen: () => void
}) {
  const assigned = nodes.filter((n) => n.topology_id === topology.id)
  const hasServer = assigned.some((n) => n.runs_server)
  const hasProxy = assigned.some((n) => n.runs_proxy)
  const build = builds.find((b) => b.id === topology.current_build_id)

  return (
    <button
      onClick={onOpen}
      className={`flex flex-col gap-2.5 rounded-xl border border-slate-800 border-l-[3px] ${
        STRIPE_CLASSES[topology.deploy_status ?? 'none']
      } bg-slate-900 p-4 text-left shadow-lg hover:border-accent`}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="font-semibold">{topology.name}</span>
        <StatusBadge status={topology.deploy_status ?? 'new'} />
      </div>
      <div className="flex flex-wrap items-center gap-x-3.5 gap-y-1 text-xs text-slate-500">
        <span>
          <b className="font-medium text-slate-300">{assigned.length}</b> node{assigned.length === 1 ? '' : 's'}
        </span>
        <RoleChip label="server" on={hasServer} />
        <RoleChip label="proxy" on={hasProxy} />
      </div>
      <div className="font-mono text-xs text-slate-500">
        {build ? `${build.git_ref} @ ${build.commit_sha?.slice(0, 7) ?? build.id.slice(0, 7)}` : '— no build —'}
      </div>
    </button>
  )
}

function RoleChip({ label, on }: { label: string; on: boolean }) {
  return (
    <span
      className={`rounded border px-1.5 py-0.5 font-mono text-[11px] ${
        on ? 'border-accent/50 bg-accent/10 text-accent' : 'border-slate-700 text-slate-600'
      }`}
    >
      {label}
    </span>
  )
}
