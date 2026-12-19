/** Keep only a dispatch identity; conversation and provider data stay in the daemon. */
export function createRecoveryDispatchJournal(scope: string, storage: Storage) {
  const key = (task: string) =>
    `goddard.one.recovery-dispatch.v1:${JSON.stringify([scope, task])}`
  function read(task: string) {
    const value = storage.getItem(key(task))
    if (value !== null && !/^[0-9a-f-]{36}$/i.test(value))
      throw new Error('The task recovery record is invalid.')
    return value
  }
  function clear(task: string, id: string) {
    const current = read(task)
    if (current === null) return
    if (current !== id) throw new Error('The task recovery record changed.')
    storage.removeItem(key(task))
    if (read(task) !== null) throw new Error('Could not clear task recovery.')
  }
  function begin(task: string) {
    if (read(task)) throw new Error('Check the previous task recovery first.')
    const id = crypto.randomUUID()
    storage.setItem(key(task), id)
    if (read(task) !== id) throw new Error('Could not save task recovery.')
    return id
  }
  return { read, begin, clear }
}

export type RecoveryDispatchJournal = ReturnType<
  typeof createRecoveryDispatchJournal
>
