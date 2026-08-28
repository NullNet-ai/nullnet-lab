import type { ReactNode } from 'react'
import { Card } from './Card'

type Props<T> = {
  title: string
  data: T[] | null
  error: string | null
  loading: boolean
  /** Shown instead of `children` when the fetch succeeded but came back
   * empty — expected everywhere in Phase 4, since there's no Proxmox
   * adapter yet to populate any of these lists. */
  emptyMessage: string
  children: (data: T[]) => ReactNode
}

/**
 * A titled panel around one overview resource list, handling the
 * loading/error/empty states every such list needs the same way — callers
 * only supply how to render the non-empty case.
 */
export function Section<T>({ title, data, error, loading, emptyMessage, children }: Props<T>) {
  return (
    <Card>
      <h2 className="text-lg font-semibold">{title}</h2>
      <div className="mt-3">
        {loading && <p className="text-slate-400">loading…</p>}
        {error && <p className="text-red-400">{error}</p>}
        {!loading && !error && data && (data.length === 0 ? (
          <p className="text-slate-500">{emptyMessage}</p>
        ) : (
          children(data)
        ))}
      </div>
    </Card>
  )
}
