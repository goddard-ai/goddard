/** Coalesce live changes without cancelling a scan already in flight. */
export function createTranscriptFindRefresh(
  scan: () => Promise<void>,
  delay = 2000,
  timers = { set: setTimeout, clear: clearTimeout },
) {
  let stopped = false
  let running = false
  let dirty = false
  let timer: ReturnType<typeof setTimeout> | undefined

  function schedule(wait = delay) {
    if (stopped) return
    dirty = true
    if (running || timer) return
    timer = timers.set(() => {
      timer = undefined
      void run()
    }, wait)
  }

  async function run() {
    if (stopped || running || !dirty) return
    dirty = false
    running = true
    try {
      await scan()
    } finally {
      running = false
      if (dirty) schedule()
    }
  }

  return {
    schedule,
    stop() {
      stopped = true
      if (timer) timers.clear(timer)
    },
  }
}

type Match = { entryId: string; field?: string; offset?: number }

/** Preserve an occurrence where possible, even when earlier matches change. */
export function retainedTranscriptMatch(
  previous: readonly Match[],
  selected: number,
  next: readonly Match[],
) {
  if (!next.length) return 0
  const current = previous[selected]
  if (!current) return 0
  const same = (match: Match) =>
    match.entryId === current.entryId &&
    match.field === current.field &&
    match.offset === current.offset
  const ordinal = previous.slice(0, selected).filter(same).length
  let seen = 0
  const index = next.findIndex((match) => same(match) && seen++ === ordinal)
  return index < 0 ? Math.min(selected, next.length - 1) : index
}
