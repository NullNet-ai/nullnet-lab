import { API } from '../../api/client'
import type { NodeContainersResponse } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { useIntervalWhen } from '../../hooks/useIntervalWhen'
import { RestartContainerButton } from './RestartContainerButton'

/** One node's live container list — the surface `BuildDetailPage` is the
 * only existing precedent for (an id-scoped page with its own polling).
 * Unlike a build or a deploy, container state can change from outside
 * nullnet-lab's own actions at any moment (an operator SSHing in by hand, a
 * crashed process), so this polls unconditionally while mounted rather than
 * only while something nullnet-lab itself kicked off is still in flight. */
export function NodeDetailPage({ nodeId, nodeName, onBack }: { nodeId: string; nodeName: string; onBack: () => void }) {
  const {
    data,
    error,
    loading,
    reload,
  } = useFetch<NodeContainersResponse>(`${API.nodes}/${nodeId}/containers`)
  useIntervalWhen(true, reload, 5000)

  return (
    <div>
      <div className="mb-2.5 flex items-center gap-1.5 text-xs text-slate-500">
        <button onClick={onBack} className="underline decoration-slate-600 underline-offset-2 hover:text-slate-300">
          Nodes
        </button>
        <span>/</span>
        <span>{nodeName}</span>
      </div>

      <p className="mb-2 pl-0.5 font-display text-xs font-semibold uppercase tracking-wide text-slate-500">
        Containers
      </p>

      {loading && !data && <p className="text-slate-500">loading…</p>}
      {error && <p className="text-bad">{error}</p>}
      {data && data.containers.length === 0 && <p className="text-slate-500">no containers on this node</p>}

      {data && data.containers.length > 0 && (
        <div className="overflow-x-auto rounded-xl border border-slate-800 bg-slate-900">
          <table className="w-full text-left text-sm">
            <thead className="text-xs text-slate-500">
              <tr>
                <th className="border-b border-slate-800 px-4 py-2 font-medium">container</th>
                <th className="border-b border-slate-800 px-4 py-2 font-medium">image</th>
                <th className="border-b border-slate-800 px-4 py-2 font-medium">state</th>
                <th className="border-b border-slate-800 px-4 py-2 font-medium">stack</th>
                <th className="border-b border-slate-800 px-4 py-2 font-medium"></th>
              </tr>
            </thead>
            <tbody>
              {data.containers.map((c) => (
                <tr key={c.id} className="border-b border-slate-900 last:border-0">
                  <td className="px-4 py-2">{c.name}</td>
                  <td className="px-4 py-2 font-mono text-xs text-slate-400">{c.image}</td>
                  <td className="px-4 py-2 text-slate-400">{c.status}</td>
                  <td className="px-4 py-2">
                    {c.managed ? (
                      <span className="text-slate-300">{c.stack_name}</span>
                    ) : (
                      <span className="text-slate-600" title="not created by a nullnet-lab Stack">
                        unmanaged
                      </span>
                    )}
                  </td>
                  <td className="px-4 py-2">
                    <RestartContainerButton nodeId={nodeId} containerName={c.name} onChanged={reload} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  )
}
