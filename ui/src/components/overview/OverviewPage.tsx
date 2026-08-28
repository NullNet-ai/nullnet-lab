import { BackendsSection } from './BackendsSection'
import { BuildsSection } from './BuildsSection'
import { EntriesSection } from './EntriesSection'
import { NodesSection } from './NodesSection'

/** Read-only view of everything Nullnet-Lab knows about so far. No
 * create/edit/deploy actions yet — those need Phase 5+ (the Backend
 * abstraction) underneath them first. */
export function OverviewPage() {
  return (
    <div className="space-y-6">
      <BackendsSection />
      <EntriesSection />
      <BuildsSection />
      <NodesSection />
    </div>
  )
}
