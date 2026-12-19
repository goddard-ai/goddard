import { loadSteerIds, saveSteerIds } from './steer-storage'

const key = 'goddard.one.uncertain-steers.v1'

/** Persist dispatch identities before sending, without storing prompt content. */
export function createSteerDeliveryLedger(daemon: string) {
  const entries = loadSteerIds(key, daemon)
  const persist = () => saveSteerIds(key, daemon, entries)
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
