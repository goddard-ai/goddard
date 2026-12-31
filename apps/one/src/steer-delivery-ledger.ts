import { loadSteerIds, saveSteerIds } from './steer-storage'

const key = 'goddard.one.uncertain-steers.v1'

/** Persist dispatch identities before sending, without storing prompt content. */
export function createSteerDeliveryLedger(daemon: string, legacyHost?: string) {
  const entries = loadSteerIds(key, daemon)
  // Early previews recorded only the host ID. Never transfer or delete those
  // receipts on behalf of an unproven owner. An exact task + queued message
  // match still fences automatic replay after an upgrade.
  const legacy = legacyHost ? loadSteerIds(key, legacyHost) : undefined
  const persist = () => saveSteerIds(key, daemon, entries)
  return {
    has: (task: string, id: string) => !!(entries.get(task)?.has(id) || legacy?.get(task)?.has(id)),
    ids(task: string, queued?: ReadonlySet<string>) {
      const stored = entries.get(task) ?? new Set<string>()
      const prior = legacy?.get(task)
      if (!prior || !queued) return stored
      const ids = new Set(stored)
      for (const id of prior) if (queued.has(id)) ids.add(id)
      return ids
    },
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
