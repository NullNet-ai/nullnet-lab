import { useCallback, useEffect, useState } from 'react'
import { fetchJson } from '../api/client'

type FetchState<T> = {
  data: T | null
  error: string | null
  loading: boolean
  /** Re-runs the fetch on demand (e.g. after a related save elsewhere). */
  reload: () => void
}

/**
 * Fetches `url` as JSON on mount and whenever `url` changes, exposing a
 * `reload` to re-run it on demand. Every panel/section in this app reads
 * from the backend the same way, so that boilerplate lives here once
 * instead of being hand-rolled per component.
 */
export function useFetch<T>(url: string): FetchState<T> {
  const [data, setData] = useState<T | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [tick, setTick] = useState(0)

  // Deliberately doesn't reset `loading` to `true` here on refetch (url/tick
  // change): `loading` starts `true` from useState above and only ever
  // flips `false` in `.finally`, so a reload shows the previous data until
  // the new response lands instead of flashing back to "loading…" —
  // also keeps this effect's only direct state updates inside the
  // then/catch/finally callbacks, not the effect body itself.
  useEffect(() => {
    let cancelled = false
    fetchJson<T>(url)
      .then((value) => {
        if (cancelled) return
        setData(value)
        setError(null)
      })
      .catch((e: unknown) => {
        if (cancelled) return
        setError(e instanceof Error ? e.message : String(e))
      })
      .finally(() => {
        if (!cancelled) setLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [url, tick])

  const reload = useCallback(() => setTick((t) => t + 1), [])

  return { data, error, loading, reload }
}
