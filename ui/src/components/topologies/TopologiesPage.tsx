import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Build, CreateTopologyRequest, Node, Topology } from '../../api/types'
import { Card } from '../layout/Card'
import { PageHeader } from '../layout/PageHeader'
import { AddTopologyForm } from './AddTopologyForm'
import { TopologyCard } from './TopologyCard'

/** Landing page: every Topology as a card, replacing the old flat table —
 * a Topology missing a role or mid-deploy is now visible at a glance
 * without opening it. Click a card to drill into `TopologyDetailPage`. */
export function TopologiesPage({
  topologies,
  topologiesError,
  topologiesLoading,
  reloadTopologies,
  nodes,
  builds,
  onOpen,
}: {
  topologies: Topology[] | null
  topologiesError: string | null
  topologiesLoading: boolean
  reloadTopologies: () => void
  nodes: Node[]
  builds: Build[]
  onOpen: (id: string) => void
}) {
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

  const save = async (name: string) => {
    setSaving(true)
    setSaveError(null)
    try {
      const body: CreateTopologyRequest = { name }
      await fetchJson(API.topologies, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      setAdding(false)
      reloadTopologies()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div>
      <PageHeader
        title="Topologies"
        subtitle="Deployable node groups. Click one to manage its nodes, build, and config."
        action={
          !adding && (
            <button
              onClick={() => setAdding(true)}
              className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105"
            >
              + New topology
            </button>
          )
        }
      />

      {adding && (
        <div className="mb-4">
          <Card>
            <AddTopologyForm saving={saving} error={saveError} onCancel={() => setAdding(false)} onSave={save} />
          </Card>
        </div>
      )}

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
