import { NAV_ITEMS, type View } from '../../lib/nav'

type Props = {
  view: View
  onNavigate: (view: View) => void
  counts: Partial<Record<View, number>>
}

/** Persistent left nav — replaces the flat stack of sections
 * `OverviewPage` used to render all at once. `counts` renders a small
 * badge next to each item when its list has loaded; omitted (still
 * loading) shows nothing rather than a misleading `0`. */
export function Sidebar({ view, onNavigate, counts }: Props) {
  return (
    <aside className="flex w-56 shrink-0 flex-col gap-6 border-r border-slate-800 bg-slate-900 px-3.5 py-5">
      <div className="flex items-center gap-2 px-1.5">
        <div className="h-5 w-5 shrink-0 rounded bg-accent" aria-hidden="true" />
        <span className="font-display text-[15.5px] font-bold tracking-wide">nullnet-lab</span>
      </div>

      <nav className="flex flex-col gap-0.5">
        {NAV_ITEMS.map((item) => {
          const active = item.view === view
          const count = counts[item.view]
          return (
            <button
              key={item.view}
              onClick={() => onNavigate(item.view)}
              className={`flex items-center gap-2 rounded-lg px-2.5 py-2 text-left font-display text-[13.5px] font-medium tracking-wide ${
                active ? 'bg-accent/15 text-slate-100' : 'text-slate-400 hover:bg-slate-800 hover:text-slate-100'
              }`}
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${active ? 'bg-accent' : 'bg-slate-700'}`} />
              {item.label}
              {count !== undefined && (
                <span className="ml-auto rounded-full bg-slate-800 px-1.5 font-mono text-[11px] text-slate-400">
                  {count}
                </span>
              )}
            </button>
          )
        })}
      </nav>
    </aside>
  )
}
