import { API } from '../../api/client'
import type { Backend } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { formatTimestamp } from '../../lib/format'
import { Section } from '../layout/Section'
import { ResourceTable } from './ResourceTable'

export function BackendsSection() {
  const { data, error, loading } = useFetch<Backend[]>(API.backends)

  return (
    <Section
      title="Backends"
      data={data}
      error={error}
      loading={loading}
      emptyMessage="no backends configured yet — Proxmox adapter lands in Phase 5"
    >
      {(backends) => (
        <ResourceTable
          rows={backends}
          rowKey={(b) => b.id}
          columns={[
            { header: 'name', render: (b) => b.name },
            { header: 'kind', render: (b) => b.kind },
            { header: 'API URL', render: (b) => b.api_url },
            { header: 'created', render: (b) => formatTimestamp(b.created_at) },
          ]}
        />
      )}
    </Section>
  )
}
