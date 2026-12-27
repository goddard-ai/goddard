import { checkoutPublisher } from './git-suggestions'
import type { BranchSnapshot, WakuClient } from '@waku/client'
import { inspectBranches } from './branch-choice'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'

export type ChangeCounts = { additions: number; deletions: number }

export async function readTaskChangeCounts(
  client: WakuClient,
  cwd: string,
): Promise<ChangeCounts | null> {
  const snapshot = await inspectBranches(client, cwd)
  return changeCounts(snapshot)
}
function changeCounts(snapshot: BranchSnapshot | null) {
  if (!snapshot || !(snapshot.additions > 0 || snapshot.deletions > 0)) return null
  return { additions: snapshot.additions, deletions: snapshot.deletions }
}

// A checkout mutation can arrive while Git is still counting. Discard the
// superseded reply and run one fresh inspection for the whole burst.
export function watchTaskChangeCounts(
  client: WakuClient,
  taskId: string,
  cwd: string,
  publish: (counts: ChangeCounts | null) => void,
) {
  const branch = checkoutPublisher(client, taskId, cwd)
  let disposed = false
  let pending = false
  let dirty = false
  async function refresh() {
    if (disposed || !client.connected) return
    branch.clear()
    if (pending) {
      dirty = true
      return
    }
    pending = true
    do {
      dirty = false
      const snapshot = await inspectBranches(client, cwd).catch(() => null)
      if (!disposed && !dirty && client.connected) {
        branch.publish(snapshot)
        publish(changeCounts(snapshot))
      }
    } while (!disposed && dirty && client.connected)
    pending = false
  }
  const unsubscribe = subscribeWorkspaceInvalidation(client, taskId, refresh, cwd)
  // The client immediately delivers its current connection state.
  const disconnect = client.subscribeConnectionState((state) => {
    if (state === 'connected') void refresh()
    else {
      dirty = true
      branch.clear()
      publish(null)
    }
  })
  return {
    refresh,
    dispose() {
      disposed = true
      branch.clear()
      unsubscribe()
      disconnect()
    },
  }
}
