import { useEffect, useLayoutEffect, useMemo, useState } from 'react'
import { createForkRecovery } from './fork-recovery'

/** Resolve the saved marker before enabling another fork of this task. */
export function useForkRecovery(scope: string | null, taskId: string | null, privateTask: boolean) {
  const key = scope && taskId ? JSON.stringify([scope, taskId, privateTask]) : null
  const journal = useMemo(
    () => (scope && taskId ? createForkRecovery(scope, taskId, privateTask) : null),
    [scope, taskId, privateTask],
  )
  const [state, setState] = useState<{ key: string | null; marker: string | null; error: boolean }>()
  useLayoutEffect(() => {
    journal?.activate()
  }, [journal])
  useEffect(() => {
    if (!key || !journal) return
    let active = true
    function load() {
      try {
        const marker = journal!.read()
        if (active) setState({ key, marker, error: false })
      } catch {
        if (active) setState({ key, marker: null, error: true })
      }
    }
    load()
    const timer = setInterval(load, 5000)
    return () => {
      active = false
      clearInterval(timer)
    }
  }, [key, journal])
  const resolved = state?.key === key && key !== null
  function begin() {
    if (!journal || !resolved || state?.error || state?.marker)
      throw new Error('Fork recovery is not ready.')
    const marker = journal.begin()
    setState({ key, marker, error: false })
    return marker
  }
  function clear(marker: string) {
    if (!journal) throw new Error('Fork recovery is not ready.')
    journal.clear(marker)
    setState((previous) =>
      previous?.key === key ? { key, marker: null, error: false } : previous,
    )
  }
  function matches(marker: string) {
    return !!journal && journal.read() === marker
  }
  return {
    ready: !!resolved && !state?.error,
    pending: resolved ? (state?.marker ?? null) : null,
    error: !!resolved && !!state?.error,
    begin,
    clear,
    matches,
  }
}
