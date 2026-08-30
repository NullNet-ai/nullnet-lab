import { useState } from 'react'
import type { Backend, Build, Node, Topology } from '../../api/types'
import { PageHeader } from '../layout/PageHeader'
import { TopologyCard } from './TopologyCard'
import { TopologyWizard } from './wizard/TopologyWizard'

/** Landing page: every Topology as a card, replacing the old flat table —
 * a Topology missing a role or mid-deploy is now visible at a glance
 * without opening it. Click a card to drill into `TopologyDetailPage`.
 * "+ New topology" no longer opens a bare name-only form — creating one is
 * a `TopologyWizard` flow (pick nodes, verify reachability, assign roles,
 * build & deploy), replacing this page outright while it's open the same
 * way `TopologyDetailPage` does for an opened card. */
export function TopologiesPage({
  topologies,
  topologiesError,
  topologiesLoading,
  reloadTopologies,
  nodes,
  reloadNodes,
  builds,
  reloadBuilds,
  backends,
  onOpen,
}: {
  topologies: Topology[] | null
  topologiesError: string | null
  topologiesLoading: boolean
  reloadTopologies: () => void
  nodes: Node[]
  reloadNodes: () => void
  builds: Build[]
  reloadBuilds: () => void
  backends: Backend[]
  onOpen: (id: string) => void
}) {
  const [wizardOpen, setWizardOpen] = useState(false)

  if (wizardOpen) {
    return (
      <div>
        <PageHeader
          title="New topology"
          subtitle="Select nodes, verify they can reach each other, assign roles, then build & deploy."
        />
        <TopologyWizard
          nodes={nodes}
          backends={backends}
          builds={builds}
          topologies={topologies ?? []}
          reloadTopologies={reloadTopologies}
          reloadNodes={reloadNodes}
          reloadBuilds={reloadBuilds}
          onFinish={(id) => {
            setWizardOpen(false)
            onOpen(id)
          }}
          onCancel={() => setWizardOpen(false)}
        />
      </div>
    )
  }

  return (
    <div>
      <PageHeader
        title="Topologies"
        subtitle="Deployable node groups. Click one to manage its nodes, build, and config."
        action={
          <button
            onClick={() => setWizardOpen(true)}
            className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105"
          >
            + New topology
          </button>
        }
      />

      {topologiesLoading && <p className="text-slate-500">loading…</p>}
      {topologiesError && <p className="text-bad">{topologiesError}</p>}
      {!topologiesLoading && !topologiesError && topologies && (
        topologies.length === 0 ? (
          <p className="text-slate-500">no Topologies yet</p>
        ) : (
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {topologies.map((t) => (
              <TopologyCard key={t.id} topology={t} nodes={nodes} builds={builds} onOpen={() => onOpen(t.id)} />
            ))}
          </div>
        )
      )}
    </div>
  )
}
