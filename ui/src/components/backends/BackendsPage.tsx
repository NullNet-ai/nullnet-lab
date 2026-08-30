import { useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { Backend } from '../../api/types'
import { Card } from '../layout/Card'
import { PageHeader } from '../layout/PageHeader'
import { formatGb, formatUptime } from '../../lib/format'
import { AddBackendForm } from './AddBackendForm'
import { BackendStatusCell } from './BackendStatusCell'
import { DeleteBackendButton } from './DeleteBackendButton'
import { GoldenTemplateStatusCell } from './GoldenTemplateStatusCell'

/** Backends as a card grid — infrastructure adapters nodes get provisioned
 * on, one card each with its live status and golden-template progress. */
export function BackendsPage({
  backends,
  backendsError,
  backendsLoading,
  reloadBackends,
}: {
  backends: Backend[] | null
  backendsError: string | null
  backendsLoading: boolean
  reloadBackends: () => void
}) {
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
      reloadBackends()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div>
      <PageHeader
        title="Backends"
        subtitle="Infrastructure adapters nodes are provisioned on."
        action={
          !adding && (
            <button
              onClick={() => setAdding(true)}
              className="rounded-lg bg-accent px-3.5 py-1.5 text-sm font-medium text-slate-950 hover:brightness-105"
            >
              + Add backend
            </button>
          )
        }
      />

      {adding && (
        <div className="mb-4">
          <Card>
            <AddBackendForm saving={saving} error={saveError} onCancel={() => setAdding(false)} onSave={save} />
          </Card>
        </div>
      )}

      {backendsLoading && <p className="text-slate-500">loading…</p>}
      {backendsError && <p className="text-bad">{backendsError}</p>}
      {!backendsLoading && !backendsError && backends && (
        backends.length === 0 ? (
          <p className="text-slate-500">no backends configured yet</p>
        ) : (
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {backends.map((b) => (
              <div key={b.id} className="flex flex-col gap-2.5 rounded-xl border border-slate-800 bg-slate-900 p-4 shadow-lg">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold">{b.name}</span>
                  <BackendStatusCell status={b.status} />
                </div>
                <div className="font-mono text-xs text-slate-500">{b.api_url}</div>
                <div className="flex flex-wrap items-center gap-x-3.5 gap-y-1 text-xs text-slate-500">
                  <span>golden template: <GoldenTemplateStatusCell backendId={b.id} /></span>
                </div>
                {b.status.mem_used_bytes != null && b.status.mem_total_bytes != null && (
                  <div className="text-xs text-slate-500">
                    memory: {formatGb(b.status.mem_used_bytes)} / {formatGb(b.status.mem_total_bytes)}
                    {b.status.uptime_secs != null && <> · up {formatUptime(b.status.uptime_secs)}</>}
                  </div>
                )}
                <div className="mt-1">
                  <DeleteBackendButton backendId={b.id} onDeleted={reloadBackends} />
                </div>
              </div>
            ))}
          </div>
        )
      )}
    </div>
  )
}
