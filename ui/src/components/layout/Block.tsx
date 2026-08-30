import type { ReactNode } from 'react'

/** A titled panel with a header bar — the shape every section of a detail
 * page (Nodes/Build/Config/Deploy log on `TopologyDetailPage`) shares.
 * Distinct from `Card`: `Card` is a plain bordered box for a standalone
 * form; `Block` is for one labeled section among several stacked ones. */
export function Block({ title, aside, children }: { title: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="mb-4 overflow-hidden rounded-xl border border-slate-800 bg-slate-900">
      <div className="flex items-center justify-between gap-3 border-b border-slate-800 bg-slate-800/40 px-4 py-3">
        <h2 className="font-display text-[13px] font-semibold uppercase tracking-wide text-slate-400">{title}</h2>
        {aside}
      </div>
      <div className="p-4">{children}</div>
    </section>
  )
}
