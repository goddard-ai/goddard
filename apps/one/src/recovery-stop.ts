import type { WakuClient } from '@waku/client'

const listeners = new WeakMap<WakuClient, Set<(taskId: string) => boolean>>()

export function registerRecoveryStop(
  client: WakuClient,
  listener: (taskId: string) => boolean,
) {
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

/** Stop every pending recovery for this task on this exact connection. */
export function stopTaskRecovery(client: WakuClient, taskId: string): boolean {
  let stopped = false
  for (const listener of listeners.get(client) ?? [])
    stopped = listener(taskId) || stopped
  return stopped
}
