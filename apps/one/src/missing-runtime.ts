import type { WakuClient } from '@waku/client'

const listeners = new WeakMap<WakuClient, Set<(taskId: string) => void>>()

export function registerMissingRuntime(client: WakuClient, listener: (taskId: string) => void) {
  let current = listeners.get(client)
  if (!current) {
    current = new Set()
    listeners.set(client, current)
  }
  current.add(listener)
  return () => {
    current.delete(listener)
    if (!current.size) listeners.delete(client)
  }
}

/** Report an attachment miss only to the recovery owner of this connection. */
export function reportMissingRuntime(client: WakuClient, taskId: string) {
  for (const listener of listeners.get(client) ?? []) listener(taskId)
}
