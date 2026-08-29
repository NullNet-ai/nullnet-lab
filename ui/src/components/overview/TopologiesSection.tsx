import { useEffect, useRef, useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Build, CreateTopologyRequest, Topology } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { AddTopologyForm } from '../topologies/AddTopologyForm'
import { DeployTopologyButton } from '../topologies/DeployTopologyButton'
import { TopologyDeployStatusCell } from '../topologies/TopologyDeployStatusCell'
import { TriggerBuildForm } from '../topologies/TriggerBuildForm'
import { Card } from '../layout/Card'
import { Section } from '../layout/Section'
import { formatTimestamp } from '../../lib/format'
import { ResourceTable } from './ResourceTable'

const ACTIVE_DEPLOY_STATUSES = new Set(['deploying'])
const ACTIVE_BUILD_STATUSES = new Set(['pending', 'building'])

export function TopologiesSection() {
  const { data, error, loading, reload } = useFetch<Topology[]>(API.topologies)
  // A build only links back to its Topology (`current_build_id`) once it
  // succeeds — while one's still queued/running for a Topology that has no
  // build yet, there's nothing on the `Topology` row itself to poll on, so
  // this also watches the builds list directly (any build in progress
  // anywhere keeps the whole Topologies list refreshing, not just its own
  // Topology's — simpler than tracking which just-triggered build belongs to
  // which row, and harmless since there's normally only one in flight at
  // a time anyway, the queue being what it is).
  const { data: builds, reload: reloadBuilds } = useFetch<Build[]>(API.builds)
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const intervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  // Same whole-list polling `NodesSection` uses while any row is still
  // provisioning — `list_topologies` already returns everything a row needs
  // to render, so no dedicated per-topology status endpoint is needed.
  useEffect(() => {
    const anyActive =
      (data ?? []).some((e) => ACTIVE_DEPLOY_STATUSES.has(e.deploy_status ?? '')) ||
      (builds ?? []).some((b) => ACTIVE_BUILD_STATUSES.has(b.status))
    if (anyActive && intervalRef.current === null) {
      intervalRef.current = setInterval(() => {
        reload()
        reloadBuilds()
      }, 3000)
    } else if (!anyActive && intervalRef.current !== null) {
      clearInterval(intervalRef.current)
      intervalRef.current = null
    }
    return () => {
      if (intervalRef.current !== null) {
        clearInterval(intervalRef.current)
        intervalRef.current = null
      }
    }
  }, [data, builds, reload, reloadBuilds])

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
      reload()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="space-y-4">
      <Card>
        {adding ? (
          <AddTopologyForm saving={saving} error={saveError} onCancel={() => setAdding(false)} onSave={save} />
        ) : (
          <button
            onClick={() => setAdding(true)}
            className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500"
          >
            + add topology
          </button>
        )}
      </Card>

      <Section title="Topologies" data={data} error={error} loading={loading} emptyMessage="no Topologies yet">
        {(topologies) => (
          <ResourceTable
            rows={topologies}
            rowKey={(e) => e.id}
            columns={[
              { header: 'name', render: (e) => e.name },
              {
                header: 'build',
                render: (e) =>
                  e.current_build_id ? (
                    <span className="text-slate-400">{e.current_build_id.slice(0, 8)}</span>
                  ) : (
                    <TriggerBuildForm
                      topology={e}
                      onChanged={() => {
                        reload()
                        reloadBuilds()
                      }}
                    />
                  ),
              },
              {
                header: 'deploy',
                render: (e) => (
                  <div className="space-y-1">
                    <TopologyDeployStatusCell topology={e} />
                    {e.current_build_id && <DeployTopologyButton topology={e} onChanged={reload} />}
                  </div>
                ),
              },
              { header: 'created', render: (e) => formatTimestamp(e.created_at) },
            ]}
          />
        )}
      </Section>
    </div>
  )
}
