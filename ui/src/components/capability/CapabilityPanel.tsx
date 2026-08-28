import type { Capability } from '../../api/types'
import { Card } from '../layout/Card'
import { HardwareStatus } from './HardwareStatus'
import { SoftwareStatus } from './SoftwareStatus'

/** The machine capability status panel — hardware (RAM/disk/CPU) and
 * software (build toolchain) gates, as reported by `GET /api/capability`. */
export function CapabilityPanel({ data }: { data: Capability | null }) {
  if (!data) return null

  return (
    <Card>
      <h2 className="text-lg font-semibold">machine capability</h2>
      <div className="mt-3 space-y-1 text-sm">
        <HardwareStatus report={data.hardware} />
        <SoftwareStatus gate={data.software} />
      </div>
    </Card>
  )
}
