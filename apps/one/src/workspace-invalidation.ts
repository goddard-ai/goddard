import type { WakuClient } from '@waku/client'

// Runtime events belong to a client connection as well as a task. A replacement
// connection must not refresh a panel attached to the old one.
const listeners = new WeakMap<WakuClient, Map<string, Set<() => void>>>()

export function subscribeWorkspaceInvalidation(
  client: WakuClient,
  taskId: string,
  listener: () => void,
): () => void {
  let tasks = listeners.get(client)
  if (!tasks) {
    tasks = new Map()
    listeners.set(client, tasks)
  }
  let taskListeners = tasks.get(taskId)
  if (!taskListeners) {
    taskListeners = new Set()
    tasks.set(taskId, taskListeners)
  }
  taskListeners.add(listener)
  let active = true
  return () => {
    if (!active) return
    active = false
    taskListeners.delete(listener)
    if (!taskListeners.size) tasks.delete(taskId)
    if (!tasks.size) listeners.delete(client)
  }
}

export function invalidateTaskWorkspace(client: WakuClient, taskId: string): void {
  for (const listener of listeners.get(client)?.get(taskId) ?? []) listener()
}
