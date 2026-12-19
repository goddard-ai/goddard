export type QueueSaveEntry = { messageId: string; steerTurnId?: string | null }

/** Keep only identities locally; the prompt itself remains in the daemon and composer. */
export function createQueueSaveJournal(daemon: string) {
  const key = `goddard.one.queue-save.v1:${JSON.stringify(daemon)}`
  const attempts = new Map<string, string>()
  function read(): Map<string, QueueSaveEntry> {
    const storage = globalThis.localStorage
    if (!storage) throw new Error('Follow-up recovery storage is unavailable.')
    const raw = storage.getItem(key)
    if (raw === null) return new Map()
    let parsed: unknown
    try {
      parsed = JSON.parse(raw)
    } catch {
      throw new Error('Follow-up recovery storage is damaged.')
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
      throw new Error('Follow-up recovery storage is damaged.')
    const entries = new Map<string, QueueSaveEntry>()
    for (const [task, value] of Object.entries(parsed)) {
      if (!task || task.length > 256 || !value || typeof value !== 'object' || Array.isArray(value))
        throw new Error('Follow-up recovery storage is damaged.')
      const entry = value as Record<string, unknown>
      if (
        typeof entry.messageId !== 'string' ||
        !entry.messageId ||
        entry.messageId.length > 256 ||
        (entry.steerTurnId !== undefined &&
          entry.steerTurnId !== null &&
          (typeof entry.steerTurnId !== 'string' ||
            !entry.steerTurnId ||
            entry.steerTurnId.length > 256)) ||
        Object.keys(entry).some((key) => key !== 'messageId' && key !== 'steerTurnId')
      )
        throw new Error('Follow-up recovery storage is damaged.')
      entries.set(task, {
        messageId: entry.messageId,
        ...(entry.steerTurnId !== undefined
          ? { steerTurnId: entry.steerTurnId as string | null }
          : {}),
      })
    }
    return entries
  }
  function write(entries: Map<string, QueueSaveEntry>) {
    globalThis.localStorage.setItem(key, JSON.stringify(Object.fromEntries(entries)))
  }
  return {
    read,
    begin(task: string, entry: QueueSaveEntry) {
      const entries = read()
      if (entries.has(task)) throw new Error('Check the previous follow-up before sending again.')
      entries.set(task, entry)
      write(entries)
      attempts.set(task, entry.messageId)
    },
    attempted(task: string) {
      return attempts.get(task)
    },
    remove(task: string, messageId: string) {
      const entries = read()
      const entry = entries.get(task)
      if (!entry) return
      if (entry.messageId !== messageId) throw new Error('A different follow-up needs recovery.')
      entries.delete(task)
      write(entries)
      attempts.delete(task)
    },
  }
}

export type QueueSaveJournal = ReturnType<typeof createQueueSaveJournal>
