import { API } from './api/client'
import type { Capability } from './api/types'
import { BuilderConfigPanel } from './components/builder/BuilderConfigPanel'
import { CapabilityPanel } from './components/capability/CapabilityPanel'
import { OverviewPage } from './components/overview/OverviewPage'
import { useFetch } from './hooks/useFetch'

export default function App() {
  // Owned here, not inside CapabilityPanel: which builder is configured
  // (and so which gate applies) can change via BuilderConfigPanel's save,
  // so that panel needs a way to ask this to refresh too.
  const capability = useFetch<Capability>(API.capability)

  return (
    <div className="min-h-screen bg-slate-950 text-slate-100">
      <div className="mx-auto max-w-3xl space-y-6 px-4 py-10">
        <h1 className="text-2xl font-bold">nullnet-lab</h1>

        <BuilderConfigPanel onChange={capability.reload} />
        <CapabilityPanel data={capability.data} />
        <OverviewPage />
      </div>
    </div>
  )
}
