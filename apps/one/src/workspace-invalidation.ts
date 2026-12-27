import type { WakuClient } from '@waku/client'

type Subscription = { listener: () => void; cwd?: string }
const listeners = new WeakMap<WakuClient, Map<string, Set<Subscription>>>()

export function subscribeWorkspaceInvalidation(
  client: WakuClient,
  taskId: string,
  listener: () => void,
  cwd?: string,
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
  const subscription = { listener, cwd }
  taskListeners.add(subscription)
  return () => {
    if (!taskListeners.delete(subscription)) return
    if (!taskListeners.size) tasks.delete(taskId)
    if (!tasks.size) listeners.delete(client)
  }
}

// A picker can change a checkout with no selected task. Projects may be rooted
// below the checkout, and one project branch label can serve multiple tasks.
export function invalidateCheckout(client: WakuClient, cwd: string, taskId?: string): void {
  const tasks = listeners.get(client)
  if (!tasks) return
  const prefix = cwd.replace(/\/$/, '') + '/'
  const refresh = new Set<() => void>()
  for (const [id, subscriptions] of tasks) {
    for (const view of subscriptions) {
      if (id === taskId || view.cwd === cwd || view.cwd?.startsWith(prefix))
        refresh.add(view.listener)
    }
  }
  for (const listener of refresh) listener()
}

// Runtime events without a checkout stay scoped to their original task.
export function invalidateTaskWorkspace(client: WakuClient, taskId: string): void {
  for (const { listener } of listeners.get(client)?.get(taskId) ?? []) listener()
}
