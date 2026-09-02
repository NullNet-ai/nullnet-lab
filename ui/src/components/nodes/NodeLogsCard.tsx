import type { Node, NullnetService } from '../../api/types'
import { ServiceLogViewer } from './ServiceLogViewer'

/** Which nullnet systemd units actually run on `node` — client is
 * universal, proxy/server only where that role is flagged. Mirrors
 * `deploy::run_inner`'s own per-node role logic (`src/deploy/mod.rs`). */
function servicesFor(node: Node): NullnetService[] {
  const services: NullnetService[] = []
  if (node.runs_server) services.push('nullnet-server')
  if (node.runs_proxy) services.push('nullnet-proxy')
  services.push('nullnet-client')
  return services
}

/** One node's log viewers — one `ServiceLogViewer` per unit actually
 * running there. Used by `TopologyLogsPanel`. */
export function NodeLogsCard({ node }: { node: Node }) {
  return (
    <div className="rounded-lg border border-slate-800 p-3">
      <div className="mb-1.5 flex flex-wrap items-center gap-2">
        <span className="font-medium">{node.name}</span>
        {node.runs_server && <span className="text-xs text-slate-500">server</span>}
        {node.runs_proxy && <span className="text-xs text-slate-500">proxy</span>}
      </div>
      {node.ip ? (
        <div className="space-y-1.5">
          {servicesFor(node).map((service) => (
            <ServiceLogViewer key={service} nodeId={node.id} service={service} />
          ))}
        </div>
      ) : (
        <p className="text-xs text-slate-500">no IP yet</p>
      )}
    </div>
  )
}
