import type { RemoteQueue } from './remote-follow-ups'
import { createRewindWorkflow } from './rewind-workflow'

const fences = new WeakMap<RemoteQueue, Set<string>>()

export function fenceRemoteRewind(queue: RemoteQueue, taskId: string) {
  let held = fences.get(queue)
  if (!held) fences.set(queue, (held = new Set()))
  if (held.has(taskId)) return true
  if (!queue.beginExclusive(taskId)) return false
  held.add(taskId)
  return true
}

export function unfenceRemoteRewind(queue: RemoteQueue, taskId: string) {
  if (fences.get(queue)?.delete(taskId)) queue.endExclusive(taskId)
}

/** Check durable records before allowing background follow-up dispatch. */
export function restoreRemoteRewindFences(
  storage: Storage,
  scope: string,
  taskIds: readonly string[],
  queue: RemoteQueue,
) {
  const flow = createRewindWorkflow(storage, scope)
  for (const id of taskIds) {
    if (flow.pending(id) && !fenceRemoteRewind(queue, id))
      throw new Error('A follow-up is active while rewind recovery is pending.')
  }
}
