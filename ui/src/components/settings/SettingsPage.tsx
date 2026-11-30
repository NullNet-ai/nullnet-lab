import { API } from '../../api/client'
import { useFetch } from '../../hooks/useFetch'
import type { Capability } from '../../api/types'
import { BuilderConfigPanel } from '../builder/BuilderConfigPanel'
import { CapabilityPanel } from '../capability/CapabilityPanel'
import { PageHeader } from '../layout/PageHeader'

/** Machine capability gate + builder configuration — moved off the very
 * top of the app (where every page used to open on infra-gate details
 * first) into their own page. */
export function SettingsPage() {
  const capability = useFetch<Capability>(API.capability)
  return (
    <div>
      <PageHeader title="Settings" subtitle="Machine capability gate and builder configuration." />
      <div className="space-y-4">
        <BuilderConfigPanel onChange={capability.reload} />
        <CapabilityPanel data={capability.data} />
      </div>
    </div>
  )
}
