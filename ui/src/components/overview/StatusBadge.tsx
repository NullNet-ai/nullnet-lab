// Covers every BuildStatus/NodeStatus variant from src/db/enums.rs — an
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
}

export function StatusBadge({ status }: { status: string }) {
  return <span className={`font-mono ${COLORS[status] ?? 'text-slate-300'}`}>{status}</span>
}
