/** Top-level pages of the redesigned UI — see docs/design/phase-8-ui-mockup.html.
 * "topologies" also covers the per-Topology detail page; which one shows is
 * decided by `openTopologyId` in `App`, not by a separate view. */
export type View = 'topologies' | 'nodes' | 'backends' | 'builds' | 'settings'

export const NAV_ITEMS: { view: View; label: string }[] = [
  { view: 'topologies', label: 'Topologies' },
  { view: 'nodes', label: 'Nodes' },
  { view: 'backends', label: 'Backends' },
  { view: 'builds', label: 'Builds' },
  { view: 'settings', label: 'Settings' },
]
