import { useEffect, useRef, useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { CreateEntryRequest, Entry } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { AddEntryForm } from '../entries/AddEntryForm'
import { DeployEntryButton } from '../entries/DeployEntryButton'
import { EntryDeployStatusCell } from '../entries/EntryDeployStatusCell'
import { TriggerBuildForm } from '../entries/TriggerBuildForm'
import { Card } from '../layout/Card'
import { Section } from '../layout/Section'
import { formatTimestamp } from '../../lib/format'
import { ResourceTable } from './ResourceTable'

const ACTIVE_STATUSES = new Set(['deploying'])

export function EntriesSection() {
  const { data, error, loading, reload } = useFetch<Entry[]>(API.entries)
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const intervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  // Same whole-list polling `NodesSection` uses while any row is still
  // provisioning — `list_entries` already returns everything a row needs
  // to render, so no dedicated per-entry status endpoint is needed.
  useEffect(() => {
    const anyActive = (data ?? []).some((e) => ACTIVE_STATUSES.has(e.deploy_status ?? ''))
    if (anyActive && intervalRef.current === null) {
      intervalRef.current = setInterval(reload, 3000)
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
  }, [data, reload])

  const save = async (name: string) => {
    setSaving(true)
    setSaveError(null)
    try {
      const body: CreateEntryRequest = { name }
      await fetchJson(API.entries, {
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
          <AddEntryForm saving={saving} error={saveError} onCancel={() => setAdding(false)} onSave={save} />
        ) : (
          <button
            onClick={() => setAdding(true)}
            className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500"
          >
            + add entry
          </button>
        )}
      </Card>

      <Section title="Entries" data={data} error={error} loading={loading} emptyMessage="no Entries yet">
        {(entries) => (
          <ResourceTable
            rows={entries}
            rowKey={(e) => e.id}
            columns={[
              { header: 'name', render: (e) => e.name },
              {
                header: 'build',
                render: (e) =>
                  e.current_build_id ? (
                    <span className="text-slate-400">{e.current_build_id.slice(0, 8)}</span>
                  ) : (
                    <TriggerBuildForm entry={e} onChanged={reload} />
                  ),
              },
              {
                header: 'deploy',
                render: (e) => (
                  <div className="space-y-1">
                    <EntryDeployStatusCell entry={e} />
                    {e.current_build_id && <DeployEntryButton entry={e} onChanged={reload} />}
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
