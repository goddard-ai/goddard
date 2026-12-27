const privateRecords = new Map<string, string>()
const privacy = new Map<string, boolean>()

/** Store only an operation identity, never conversation or provider data. */
export function createForkRecovery(
  scope: string,
  taskId: string,
  privateTask: boolean,
  storage?: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>,
) {
  const key = `goddard.one.pending-fork.v1:${JSON.stringify([scope, taskId])}`
  const isPrivate = () => privacy.get(key) ?? privateTask
  function read() {
    const store = storage ?? localStorage
    const stored = store.getItem(key)
    const memory = privateRecords.get(key) ?? null
    if (stored && memory && stored !== memory)
      throw new Error('The saved fork recovery state changed.')
    const value = stored ?? memory
    if (value !== null && !/^[0-9a-f-]{36}$/i.test(value))
      throw new Error('The saved fork recovery state is invalid.')
    if (value === null) {
      privacy.delete(key)
      return null
    }
    if (isPrivate()) {
      if (value) privateRecords.set(key, value)
      if (stored) {
        store.removeItem(key)
        if (store.getItem(key) !== null)
          throw new Error('Could not protect private fork recovery state.')
      }
    } else if (memory) {
      if (!stored) {
        store.setItem(key, memory)
        if (store.getItem(key) !== memory) throw new Error('Could not save fork recovery state.')
      }
      privateRecords.delete(key)
    }
    return value
  }
  function begin() {
    if (read()) throw new Error('Check the previous fork before trying again.')
    const id = crypto.randomUUID()
    const currentPrivacy = isPrivate()
    privacy.set(key, currentPrivacy)
    if (currentPrivacy) privateRecords.set(key, id)
    else (storage ?? localStorage).setItem(key, id)
    if (read() !== id) throw new Error('Could not save fork recovery state.')
    return id
  }
  function clear(id: string) {
    if (read() !== id) throw new Error('The fork recovery state changed.')
    if (isPrivate()) privateRecords.delete(key)
    else (storage ?? localStorage).removeItem(key)
    if (read() !== null) throw new Error('Could not clear fork recovery state.')
  }
  return { activate: () => privacy.set(key, privateTask), read, begin, clear }
}

export type ForkRecoveryActions = {
  begin(): string
  clear(id: string): void
}
