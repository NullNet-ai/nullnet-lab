import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { CreateEntryRequest, Entry } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { AddEntryForm } from '../entries/AddEntryForm'
import { Card } from '../layout/Card'
import { Section } from '../layout/Section'
import { formatTimestamp } from '../../lib/format'
import { ResourceTable } from './ResourceTable'

export function EntriesSection() {
  const { data, error, loading, reload } = useFetch<Entry[]>(API.entries)
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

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
                header: 'current build',
                render: (e) => e.current_build_id ?? <span className="text-slate-600">—</span>,
              },
              { header: 'created', render: (e) => formatTimestamp(e.created_at) },
            ]}
          />
        )}
      </Section>
    </div>
  )
}
