import { API } from '../../api/client'
import type { Entry } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { formatTimestamp } from '../../lib/format'
import { Section } from '../layout/Section'
import { ResourceTable } from './ResourceTable'

export function EntriesSection() {
  const { data, error, loading } = useFetch<Entry[]>(API.entries)

  return (
    <Section
      title="Entries"
      data={data}
      error={error}
      loading={loading}
      emptyMessage="no Entries yet"
    >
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
  )
}
