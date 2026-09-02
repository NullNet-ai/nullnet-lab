import { useState } from 'react'
import { API } from './api/client'
import type { Backend, Build, Capability, Node, Stack, Topology } from './api/types'
import { AppShell } from './components/layout/AppShell'
import { BackendsPage } from './components/backends/BackendsPage'
import { BuildDetailPage } from './components/builds/BuildDetailPage'
import { BuildsPage } from './components/builds/BuildsPage'
import { NodeDetailPage } from './components/nodes/NodeDetailPage'
import { NodesPage } from './components/nodes/NodesPage'
import { SettingsPage } from './components/settings/SettingsPage'
import { TopologiesPage } from './components/topologies/TopologiesPage'
import { TopologyDetailPage } from './components/topologies/TopologyDetailPage'
import { useFetch } from './hooks/useFetch'
import { useIntervalWhen } from './hooks/useIntervalWhen'
import type { View } from './lib/nav'

const ACTIVE_DEPLOY_STATUSES = new Set(['deploying'])
const ACTIVE_BUILD_STATUSES = new Set(['pending', 'building'])
const ACTIVE_NODE_STATUSES = new Set(['preparing'])
const ACTIVE_STACK_STATUSES = new Set(['applying'])

export default function App() {
  const capability = useFetch<Capability>(API.capability)
  const backends = useFetch<Backend[]>(API.backends)
  const topologies = useFetch<Topology[]>(API.topologies)
  const builds = useFetch<Build[]>(API.builds)
  const nodes = useFetch<Node[]>(API.nodes)
  const stacks = useFetch<Stack[]>(API.stacks)

  const [view, setView] = useState<View>('topologies')
  const [openTopologyId, setOpenTopologyId] = useState<string | null>(null)
  const [openBuildId, setOpenBuildId] = useState<string | null>(null)
  const [openNodeId, setOpenNodeId] = useState<string | null>(null)

  const navigate = (v: View) => {
    setView(v)
    setOpenTopologyId(null)
    setOpenBuildId(null)
    setOpenNodeId(null)
  }

  // One shared poll instead of `TopologiesSection`/`BuildsSection`/
  // `NodesSection` each hand-rolling their own interval for the same
  // lists — any of them having something in flight anywhere keeps all of
  // them refreshing, since a Topology card's build/deploy state, a node's
  // provisioning status, and a stack's apply state can all depend on each
  // other.
  const anyInFlight =
    (topologies.data ?? []).some((t) => ACTIVE_DEPLOY_STATUSES.has(t.deploy_status ?? '')) ||
    (builds.data ?? []).some((b) => ACTIVE_BUILD_STATUSES.has(b.status)) ||
    (nodes.data ?? []).some((n) => ACTIVE_NODE_STATUSES.has(n.status)) ||
    (stacks.data ?? []).some((s) => ACTIVE_STACK_STATUSES.has(s.status))
  useIntervalWhen(
    anyInFlight,
    () => {
      topologies.reload()
      builds.reload()
      nodes.reload()
      stacks.reload()
    },
    3000,
  )

  const reloadTopologyRelated = () => {
    topologies.reload()
    nodes.reload()
    builds.reload()
    stacks.reload()
  }

  const openTopology = openTopologyId ? (topologies.data ?? []).find((t) => t.id === openTopologyId) ?? null : null

  return (
    <AppShell
      view={view}
      onNavigate={navigate}
      counts={{
        topologies: topologies.data?.length,
        nodes: nodes.data?.length,
        backends: backends.data?.length,
        builds: builds.data?.length,
      }}
    >
      {view === 'topologies' &&
        (openTopology ? (
          <TopologyDetailPage
            topology={openTopology}
            nodes={nodes.data ?? []}
            builds={builds.data ?? []}
            backends={backends.data ?? []}
            stacks={stacks.data ?? []}
            onBack={() => setOpenTopologyId(null)}
            onChanged={reloadTopologyRelated}
            onDeleted={() => {
              setOpenTopologyId(null)
              reloadTopologyRelated()
            }}
          />
        ) : (
          <TopologiesPage
            topologies={topologies.data}
            topologiesError={topologies.error}
            topologiesLoading={topologies.loading}
            reloadTopologies={topologies.reload}
            nodes={nodes.data ?? []}
            reloadNodes={nodes.reload}
            builds={builds.data ?? []}
            reloadBuilds={builds.reload}
            backends={backends.data ?? []}
            onOpen={setOpenTopologyId}
          />
        ))}

      {view === 'nodes' &&
        (() => {
          const openNode = openNodeId ? (nodes.data ?? []).find((n) => n.id === openNodeId) ?? null : null
          return openNode ? (
            <NodeDetailPage nodeId={openNode.id} nodeName={openNode.name} onBack={() => setOpenNodeId(null)} />
          ) : (
            <NodesPage
              nodes={nodes.data}
              nodesError={nodes.error}
              nodesLoading={nodes.loading}
              reloadNodes={nodes.reload}
              topologies={topologies.data ?? []}
              backends={backends.data ?? []}
              onOpen={setOpenNodeId}
            />
          )
        })()}

      {view === 'backends' && (
        <BackendsPage
          backends={backends.data}
          backendsError={backends.error}
          backendsLoading={backends.loading}
          reloadBackends={backends.reload}
        />
      )}

      {view === 'builds' &&
        (openBuildId ? (
          <BuildDetailPage
            buildId={openBuildId}
            topologies={topologies.data ?? []}
            onBack={() => setOpenBuildId(null)}
            reloadBuilds={builds.reload}
          />
        ) : (
          <BuildsPage
            builds={builds.data}
            buildsError={builds.error}
            buildsLoading={builds.loading}
            reloadBuilds={builds.reload}
            topologies={topologies.data ?? []}
            onOpen={setOpenBuildId}
          />
        ))}

      {view === 'settings' && <SettingsPage capability={capability.data} onBuilderChange={capability.reload} />}
    </AppShell>
  )
}
