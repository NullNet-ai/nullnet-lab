// Covers every BuildStatus/NodeStatus/GoldenTemplateStatus variant from
// src/db/enums.rs, plus every BackendState from src/backend/mod.rs — an
// unrecognized value (there shouldn't be one) still renders, just uncolored.
const COLORS: Record<string, string> = {
  pending: 'text-slate-400',
  building: 'text-amber-400',
  provisioning: 'text-amber-400',
  running: 'text-emerald-400',
  success: 'text-emerald-400',
  stopped: 'text-slate-400',
  failed: 'text-red-400',
  error: 'text-red-400',
  destroyed: 'text-slate-600',
  online: 'text-emerald-400',
  authorization_rejected: 'text-red-400',
  misconfigured: 'text-amber-400',
  unreachable: 'text-red-400',
  ready: 'text-emerald-400',
  // NodeStatus (current): preparing/idle/occupied/offline/error.
  preparing: 'text-amber-400',
  idle: 'text-sky-400',
  occupied: 'text-emerald-400',
  offline: 'text-slate-400',
  // DeployStatus: deploying/success/failed ('success'/'failed' already
  // covered above, shared with BuildStatus).
  deploying: 'text-amber-400',
}

export function StatusBadge({ status }: { status: string }) {
  return <span className={`font-mono ${COLORS[status] ?? 'text-slate-300'}`}>{status}</span>
}
