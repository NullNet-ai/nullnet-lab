import { useEffect, useRef, useState } from 'react'
import { API } from '../../api/client'
import type { GoldenTemplate } from '../../api/types'
import { StatusBadge } from '../overview/StatusBadge'

/** Polls `GET /api/backends/{id}/golden-template` while a backend's golden
 * template is being provisioned in the background (see
 * `api::backends::spawn_golden_template_job`), showing the step log live
 * and stopping once it lands on `ready`/`failed`. A `404` means no job was
 * ever started for this backend (predates the feature) — rendered as a
 * plain dash rather than an error, since that's not an actual problem. */
export function GoldenTemplateStatusCell({ backendId }: { backendId: string }) {
  const [template, setTemplate] = useState<GoldenTemplate | null>(null)
  const [missing, setMissing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [showLog, setShowLog] = useState(false)
  const intervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  useEffect(() => {
    let cancelled = false

    const poll = async () => {
      try {
        const res = await fetch(`${API.backends}/${backendId}/golden-template`)
        if (res.status === 404) {
          if (!cancelled) setMissing(true)
          stop()
          return
        }
        if (!res.ok) throw new Error(await res.text())
        const data = (await res.json()) as GoldenTemplate
        if (cancelled) return
        setTemplate(data)
        setError(null)
        if (data.status === 'ready' || data.status === 'failed') stop()
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e))
      }
    }

    const stop = () => {
      if (intervalRef.current !== null) {
        clearInterval(intervalRef.current)
        intervalRef.current = null
      }
    }

    poll()
    intervalRef.current = setInterval(poll, 5000)
    return () => {
      cancelled = true
      stop()
    }
  }, [backendId])

  if (missing) return <span className="text-slate-600">—</span>
  if (error) return <span className="text-xs text-red-400">{error}</span>
  if (!template) return <span className="text-slate-500">checking…</span>

  return (
    <div>
      <StatusBadge status={template.status} />
      {template.vmid != null && (
        <span className="ml-1.5 text-xs text-slate-500">VMID {template.vmid}</span>
      )}
      {template.error_message && (
        <p className="mt-0.5 text-xs text-red-400">{template.error_message}</p>
      )}
      {template.log && (
        <button
          onClick={() => setShowLog((s) => !s)}
          className="mt-0.5 block text-xs text-slate-500 underline hover:text-slate-300"
        >
          {showLog ? 'hide log' : 'show log'}
        </button>
      )}
      {showLog && (
        <pre className="mt-1 max-h-40 max-w-md overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 text-xs text-slate-400">
          {template.log}
        </pre>
      )}
    </div>
  )
}
