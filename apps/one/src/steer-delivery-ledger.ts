const key = 'goddard.one.uncertain-steers.v1'

/** Persist dispatch identities before sending, without storing prompt content. */
export function createSteerDeliveryLedger(daemon: string) {
  let all: Record<string, Record<string, string[]>> = {}
  try {
    const parsed: unknown = JSON.parse(globalThis.localStorage?.getItem(key) ?? '{}')
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) all = parsed as typeof all
  } catch {
    // A write must succeed before dispatch even when an earlier index is malformed.
  }
  const entries = new Map<string, Set<string>>()
  const stored = all[daemon]
  if (stored && typeof stored === 'object' && !Array.isArray(stored)) {
    for (const [task, ids] of Object.entries(stored)) {
      if (Array.isArray(ids)) entries.set(task, new Set(ids.filter((id) => typeof id === 'string')))
    }
  }
  function persist(): boolean {
    try {
      if (!globalThis.localStorage) return false
      all[daemon] = Object.fromEntries([...entries].map(([task, ids]) => [task, [...ids]]))
      globalThis.localStorage.setItem(key, JSON.stringify(all))
      return true
    } catch {
      return false
    }
  }
  return {
    has: (task: string, id: string) => entries.get(task)?.has(id) ?? false,
    ids: (task: string) => entries.get(task) ?? new Set<string>(),
    add(task: string, id: string): boolean {
      const ids = entries.get(task) ?? new Set<string>()
      ids.add(id)
      entries.set(task, ids)
      if (persist()) return true
      ids.delete(id)
      if (!ids.size) entries.delete(task)
      return false
    },
    remove(task: string, id: string) {
      const ids = entries.get(task)
      if (!ids?.delete(id)) return
      if (!ids.size) entries.delete(task)
      persist()
    },
  }
}
