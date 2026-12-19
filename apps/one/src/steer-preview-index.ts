import { loadSteerIds, saveSteerIds } from './steer-storage'

const key = 'goddard.one.steer-preview-ids.v1'

/** Keep only task and queue IDs locally; prompt content stays with the daemon. */
export function createSteerPreviewIndex(daemon: string) {
  const entries = loadSteerIds(key, daemon)
  const persist = () => saveSteerIds(key, daemon, entries)
  return {
    ids: (taskId: string) => entries.get(taskId) ?? new Set<string>(),
    add(taskId: string, id: string) {
      const ids = entries.get(taskId) ?? new Set<string>()
      ids.add(id)
      entries.set(taskId, ids)
      persist()
    },
    remove(taskId: string, id: string) {
      const ids = entries.get(taskId)
      if (!ids?.delete(id)) return
      if (!ids.size) entries.delete(taskId)
      persist()
    },
  }
}
