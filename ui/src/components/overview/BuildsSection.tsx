import { useEffect, useRef } from 'react'
import { API } from '../../api/client'
import type { Build } from '../../api/types'
import { BuildStatusCell } from '../builds/BuildStatusCell'
import { useFetch } from '../../hooks/useFetch'
import { formatTimestamp } from '../../lib/format'
import { Section } from '../layout/Section'
import { ResourceTable } from './ResourceTable'

const ACTIVE_STATUSES = new Set(['pending', 'building'])

export function BuildsSection() {
  const { data, error, loading, reload } = useFetch<Build[]>(API.builds)
  const intervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  // Same whole-list polling `NodesSection`/`TopologiesSection` already use —
  // a build can now sit `pending` for a real, visible duration (queued
  // behind another build), not just an instant, so this needs to actually
  // refresh on its own instead of requiring a manual reload.
  useEffect(() => {
    const anyActive = (data ?? []).some((b) => ACTIVE_STATUSES.has(b.status))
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
            { header: 'status', render: (b) => <BuildStatusCell build={b} /> },
            { header: 'created', render: (b) => formatTimestamp(b.created_at) },
          ]}
        />
      )}
    </Section>
  )
}
