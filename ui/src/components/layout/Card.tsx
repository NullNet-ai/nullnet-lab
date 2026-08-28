import type { ReactNode } from 'react'

/** The one bordered-panel look every section of this app shares. */
export function Card({ children }: { children: ReactNode }) {
  return (
    <div className="rounded-xl border border-slate-800 bg-slate-900 p-6 shadow-xl">
      {children}
    </div>
  )
}
