import { useEffect, useRef } from 'react'

/**
 * Runs `fn` every `ms` while `active` is true, stopping the moment it
 * flips false — the one live-polling shape `TopologiesSection`/
 * `BuildsSection`/`NodesSection` each hand-rolled with their own
 * `intervalRef`, now shared. `fn` is read from a ref on every tick instead
 * of being an effect dependency, so passing a fresh closure each render
 * (the normal case — it closes over `reload`) doesn't reset the timer;
 * only `active`/`ms` changing does.
 */
export function useIntervalWhen(active: boolean, fn: () => void, ms: number) {
  const fnRef = useRef(fn)
  useEffect(() => {
    fnRef.current = fn
  }, [fn])

  useEffect(() => {
    if (!active) return
    const id = setInterval(() => fnRef.current(), ms)
    return () => clearInterval(id)
  }, [active, ms])
}
