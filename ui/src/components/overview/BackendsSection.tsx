import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Backend } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { AddBackendForm } from '../backends/AddBackendForm'
import { BackendStatusCell } from '../backends/BackendStatusCell'
import { DeleteBackendButton } from '../backends/DeleteBackendButton'
import { GoldenTemplateStatusCell } from '../backends/GoldenTemplateStatusCell'
import { Card } from '../layout/Card'
import { Section } from '../layout/Section'
import { formatGb, formatTimestamp, formatUptime } from '../../lib/format'
import { ResourceTable } from './ResourceTable'

/** Backends list plus the one write path this app has today: registering a
 * new Proxmox backend. Owns the add-form's open/saving/error state; the
 * list itself is still just `useFetch` + `Section` + `ResourceTable` like
 * every other overview section. */
export function BackendsSection() {
  const { data, error, loading, reload } = useFetch<Backend[]>(API.backends)
  const [adding, setAdding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

  const save = async (fields: {
    name: string
    apiUrl: string
    node: string
    token: string
    goldenIpCidr: string
    goldenGateway: string
  }) => {
    setSaving(true)
    setSaveError(null)
    try {
      const config: Record<string, unknown> = { node: fields.node }
      if (fields.goldenIpCidr.trim() && fields.goldenGateway.trim()) {
        config.golden_template = { ip_cidr: fields.goldenIpCidr.trim(), gateway: fields.goldenGateway.trim() }
      }
      await fetchJson(API.backends, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          name: fields.name,
          kind: 'proxmox',
          api_url: fields.apiUrl,
          credential: fields.token,
          config,
        }),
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
          <AddBackendForm
            saving={saving}
            error={saveError}
            onCancel={() => setAdding(false)}
            onSave={save}
          />
        ) : (
          <button
            onClick={() => setAdding(true)}
            className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500"
          >
            + add backend
          </button>
        )}
      </Card>

      <Section
        title="Backends"
        data={data}
        error={error}
        loading={loading}
        emptyMessage="no backends configured yet"
      >
        {(backends) => (
          <ResourceTable
            rows={backends}
            rowKey={(b) => b.id}
            columns={[
              { header: 'name', render: (b) => b.name },
              { header: 'kind', render: (b) => b.kind },
              { header: 'API URL', render: (b) => b.api_url },
              { header: 'status', render: (b) => <BackendStatusCell status={b.status} /> },
              {
                header: 'golden template',
                render: (b) => <GoldenTemplateStatusCell backendId={b.id} />,
              },
              {
                header: 'memory',
                render: (b) =>
                  b.status.mem_used_bytes != null && b.status.mem_total_bytes != null
                    ? `${formatGb(b.status.mem_used_bytes)} / ${formatGb(b.status.mem_total_bytes)}`
                    : '—',
              },
              {
                header: 'uptime',
                render: (b) => (b.status.uptime_secs != null ? formatUptime(b.status.uptime_secs) : '—'),
              },
              { header: 'created', render: (b) => formatTimestamp(b.created_at) },
              {
                header: '',
                render: (b) => <DeleteBackendButton backendId={b.id} onDeleted={reload} />,
              },
            ]}
          />
        )}
      </Section>
    </div>
  )
}
