export type QueueSaveEntry = {
  messageId: string
  routedTo?: string
  steerTurnId?: string | null
  firstTurn?: { taskId: string; turnId: string }
}

/** Keep only identities locally; the prompt itself remains in the daemon and composer. */
export function createQueueSaveJournal(daemon: string, backing?: Storage) {
  const key = `goddard.one.queue-save.v1:${JSON.stringify(daemon)}`
  // Keep new-task records out of the strict v1 queue format for rollback.
  const routedKey = `goddard.one.routed-prompt.v1:${JSON.stringify(daemon)}`
  const firstKey = `goddard.one.first-turn.v1:${JSON.stringify(daemon)}`
  const attempts = new Map<string, string>()
  function read(storageKey: string): Map<string, QueueSaveEntry> {
    const storage = backing ?? globalThis.localStorage
    if (!storage) throw new Error('Message recovery storage is unavailable.')
    const raw = storage.getItem(storageKey)
    if (raw === null) return new Map()
    let parsed: unknown
    try {
      parsed = JSON.parse(raw)
    } catch {
      throw new Error('Message recovery storage is damaged.')
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
      throw new Error('Message recovery storage is damaged.')
    const entries = new Map<string, QueueSaveEntry>()
    for (const [task, value] of Object.entries(parsed)) {
      if (!task || task.length > 256 || !value || typeof value !== 'object' || Array.isArray(value))
        throw new Error('Message recovery storage is damaged.')
      const entry = value as Record<string, unknown>
      if (storageKey === firstKey) {
        const first = entry.firstTurn as Record<string, unknown> | undefined
        if (
          !task.startsWith('new:') || !task.slice(4) ||
          !first || typeof first !== 'object' ||
          typeof first.taskId !== 'string' || !first.taskId || first.taskId.length > 256 ||
          typeof first.turnId !== 'string' || !first.turnId || first.turnId.length > 256 ||
          typeof entry.messageId !== 'string' || !entry.messageId || entry.messageId.length > 256 ||
          Object.keys(first).length !== 2 || Object.keys(entry).length !== 2
        ) throw new Error('First message recovery storage is damaged.')
        entries.set(task, {
          messageId: entry.messageId,
          firstTurn: { taskId: first.taskId, turnId: first.turnId },
        })
        continue
      }
      if (
        typeof entry.messageId !== 'string' ||
        !entry.messageId ||
        entry.messageId.length > 256 ||
        (entry.steerTurnId !== undefined &&
          entry.steerTurnId !== null &&
          (typeof entry.steerTurnId !== 'string' ||
            !entry.steerTurnId ||
            entry.steerTurnId.length > 256)) ||
        (storageKey === routedKey && (typeof entry.routedTo !== 'string' || !entry.routedTo || entry.routedTo.length > 256)) ||
        Object.keys(entry).some((key) => key !== 'messageId' && key !== 'steerTurnId' &&
          !(key === 'routedTo' && storageKey === routedKey))
      )
        throw new Error('Message recovery storage is damaged.')
      entries.set(task, {
        messageId: entry.messageId,
        ...(storageKey === routedKey ? { routedTo: entry.routedTo as string } : {}),
        ...(entry.steerTurnId !== undefined
          ? { steerTurnId: entry.steerTurnId as string | null }
          : {}),
      })
    }
    return entries
  }
  function write(storageKey: string, entries: Map<string, QueueSaveEntry>) {
    const storage = backing ?? globalThis.localStorage
    storage.setItem(storageKey, JSON.stringify(Object.fromEntries(entries)))
  }
  return {
    read() {
      return new Map([...read(key), ...read(firstKey), ...read(routedKey)])
    },
    begin(task: string, entry: QueueSaveEntry) {
      const storageKey = task.startsWith('new:') ? firstKey : entry.routedTo ? routedKey : key
      const entries = read(storageKey)
      if (Boolean(entry.firstTurn) !== (storageKey === firstKey))
        throw new Error('The message recovery target changed.')
      if (entries.has(task) || (storageKey !== firstKey && read(storageKey === key ? routedKey : key).has(task))) throw new Error('Check the previous message before sending again.')
      entries.set(task, entry)
      write(storageKey, entries)
      attempts.set(task, entry.messageId)
    },
    attempted(task: string) {
      return attempts.get(task)
    },
    remove(task: string, messageId: string) {
      const storageKey = task.startsWith('new:') ? firstKey : read(routedKey).has(task) ? routedKey : key
      const entries = read(storageKey)
      const entry = entries.get(task)
      if (!entry) return
      if (entry.messageId !== messageId) throw new Error('A different message needs recovery.')
      entries.delete(task)
      write(storageKey, entries)
      attempts.delete(task)
    },
  }
}

export type QueueSaveJournal = ReturnType<typeof createQueueSaveJournal>
