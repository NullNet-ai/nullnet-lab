import type { BackendStatus } from '../../api/types'
import { StatusBadge } from '../overview/StatusBadge'

/** The status badge plus, for anything other than a clean `online`, the
 * backend's own reason underneath — an operator needs "token rejected" or
 * "node 'x' not found", not just a color. */
export function BackendStatusCell({ status }: { status: BackendStatus }) {
  return (
    <div>
      <StatusBadge status={status.state} />
      {status.error && <p className="mt-0.5 text-xs text-slate-500">{status.error}</p>}
    </div>
  )
}
