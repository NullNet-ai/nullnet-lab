import { API } from '../../api/client'
import type { Node } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { formatTimestamp } from '../../lib/format'
import { Section } from '../layout/Section'
import { ResourceTable } from './ResourceTable'
import { StatusBadge } from './StatusBadge'

export function NodesSection() {
  const { data, error, loading } = useFetch<Node[]>(API.nodes)

  return (
    <Section
      title="Nodes"
      data={data}
      error={error}
      loading={loading}
      emptyMessage="no nodes yet — created once an Entry is deployed (Phase 6)"
    >
      {(nodes) => (
        <ResourceTable
          rows={nodes}
          rowKey={(n) => n.id}
          columns={[
            { header: 'name', render: (n) => n.name },
            { header: 'role', render: (n) => n.role },
            { header: 'status', render: (n) => <StatusBadge status={n.status} /> },
            { header: 'IP', render: (n) => n.ip ?? <span className="text-slate-600">—</span> },
            { header: 'created', render: (n) => formatTimestamp(n.created_at) },
          ]}
        />
      )}
    </Section>
  )
}
