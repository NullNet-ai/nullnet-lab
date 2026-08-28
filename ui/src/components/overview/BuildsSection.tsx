import { API } from '../../api/client'
import type { Build } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { formatTimestamp } from '../../lib/format'
import { Section } from '../layout/Section'
import { ResourceTable } from './ResourceTable'
import { StatusBadge } from './StatusBadge'

export function BuildsSection() {
  const { data, error, loading } = useFetch<Build[]>(API.builds)

  return (
    <Section
      title="Builds"
      data={data}
      error={error}
      loading={loading}
      emptyMessage="no builds started yet"
    >
      {(builds) => (
        <ResourceTable
          rows={builds}
          rowKey={(b) => b.id}
          columns={[
            { header: 'git ref', render: (b) => b.git_ref },
            {
              header: 'commit',
              render: (b) => (
                <span className="font-mono text-xs">
                  {b.commit_sha?.slice(0, 12) ?? <span className="text-slate-600">—</span>}
                </span>
              ),
            },
            { header: 'status', render: (b) => <StatusBadge status={b.status} /> },
            {
              header: 'error',
              render: (b) => b.error_message ?? <span className="text-slate-600">—</span>,
            },
            { header: 'created', render: (b) => formatTimestamp(b.created_at) },
          ]}
        />
      )}
    </Section>
  )
}
