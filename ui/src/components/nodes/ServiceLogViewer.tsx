import { useState } from 'react'
import { API } from '../../api/client'
import type { NodeLogsResponse, NullnetService } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'

/** One nullnet systemd unit's live journal tail on one node —
 * `journalctl -u {service}`, same "what's true right now" reasoning as
 * `NodeDetailPage`'s container list. Collapsed by default and mounts
 * `LogBody` (which does the actual fetching/polling) only while open, so a
 * Topology with several nodes doesn't fire an SSH round trip per service
 * per node just from being opened. */
export function ServiceLogViewer({ nodeId, service }: { nodeId: string; service: NullnetService }) {
  const [open, setOpen] = useState(false)

  return (
    <div>
      <button
        onClick={() => setOpen((o) => !o)}
        className="text-xs text-slate-500 underline hover:text-slate-300"
      >
        {open ? `hide ${service} log` : `show ${service} log`}
      </button>
      {open && <LogBody nodeId={nodeId} service={service} />}
    </div>
  )
}

function LogBody({ nodeId, service }: { nodeId: string; service: NullnetService }) {
  const { data, error, loading, reload } = useFetch<NodeLogsResponse>(
    `${API.nodes}/${nodeId}/logs/${service}?lines=200`,
  )
  // Unconditional while mounted, same reasoning as the container-list poll
  // in `NodeDetailPage`: a service's journal can change from outside
  // nullnet-lab's own actions at any moment.
  useIntervalWhen(true, reload, 5000)

  return (
    <div className="mt-1 space-y-1">
      <div className="flex items-center gap-2">
        <button onClick={reload} className="text-xs text-slate-500 underline hover:text-slate-300">
          refresh
        </button>
        {loading && <span className="text-xs text-slate-600">loading…</span>}
      </div>
      {error && <p className="text-xs text-bad">{error}</p>}
      {data && (
        <pre className="max-h-72 overflow-auto whitespace-pre-wrap rounded border border-slate-800 bg-slate-950 p-2 font-mono text-xs text-slate-400">
          {data.log.trim() || '— no log entries yet —'}
        </pre>
      )}
    </div>
  )
}
