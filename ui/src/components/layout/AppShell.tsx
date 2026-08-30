import type { ReactNode } from 'react'
import type { View } from '../../lib/nav'
import { Sidebar } from './Sidebar'

type Props = {
  view: View
  onNavigate: (view: View) => void
  counts: Partial<Record<View, number>>
  children: ReactNode
}

/** The sidebar-plus-content shell every page renders inside — replaces the
 * single `max-w-3xl` column `App` used to stack every section into. */
export function AppShell({ view, onNavigate, counts, children }: Props) {
  return (
    <div className="flex min-h-screen bg-slate-950 text-slate-100">
      <Sidebar view={view} onNavigate={onNavigate} counts={counts} />
      <main className="min-w-0 flex-1 px-9 py-8">
        <div className="mx-auto max-w-4xl">{children}</div>
      </main>
    </div>
  )
}
