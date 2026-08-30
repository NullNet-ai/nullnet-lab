import type { Capability } from '../../api/types'
import { BuilderConfigPanel } from '../builder/BuilderConfigPanel'
import { CapabilityPanel } from '../capability/CapabilityPanel'
import { PageHeader } from '../layout/PageHeader'

/** Machine capability gate + builder configuration — moved off the very
 * top of the app (where every page used to open on infra-gate details
 * first) into their own page. */
export function SettingsPage({
  capability,
  onBuilderChange,
}: {
  capability: Capability | null
  onBuilderChange: () => void
}) {
  return (
    <div>
      <PageHeader title="Settings" subtitle="Machine capability gate and builder configuration." />
      <div className="space-y-4">
        <BuilderConfigPanel onChange={onBuilderChange} />
        <CapabilityPanel data={capability} />
      </div>
    </div>
  )
}
