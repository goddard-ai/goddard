import { proxy, readonly } from 'onyxia/valtio'
import type { createRemoteDaemons } from './remote-daemons'
import type { createRemoteTaskSelection } from './remote-task-selection'
import type { createRemoteFollowUps } from './remote-follow-ups'
import { forkResponse } from './response-fork'

export function createRemoteForks(
  remotes: ReturnType<typeof createRemoteDaemons>,
  selection: ReturnType<typeof createRemoteTaskSelection>,
  followUps: ReturnType<typeof createRemoteFollowUps>,
) {
  const state = proxy({
    pending: {} as Record<string, boolean>,
    notices: {} as Record<string, string>,
  })
  const owners = new WeakMap<object, number>()
  let sequence = 0
  function key(identity: object, taskId: string) {
    if (!owners.has(identity)) owners.set(identity, ++sequence)
    return JSON.stringify([owners.get(identity), taskId])
  }
  return {
    state: readonly(state),
    key,
    async fork(
      hostId: string,
      identity: object,
      taskId: string,
      target: Parameters<typeof forkResponse>[2],
    ) {
      const client = remotes.clientFor(hostId)
      const source = key(identity, taskId)
      if (!client || state.pending[source] || remotes.identityFor(hostId) !== identity) return
      const current = selection.captureVisit(hostId, taskId, client)
      if (!current()) return
      const queue = followUps.watch(hostId, identity, taskId)
      if (!queue || !queue.allowsComposerSend(taskId, client) || !queue.beginExclusive(taskId)) {
        state.notices[source] = 'Wait for the current task operation before forking.'
        return
      }
      state.pending[source] = true
      delete state.notices[source]
      let confirmed = false
      try {
        const { session, warning } = await forkResponse(client, taskId, target, current)
        confirmed = true
        if (remotes.identityFor(hostId) !== identity) return
        if (warning)
          state.notices[key(identity, session.id)] =
            'Task forked, but its checkpoints could not all be copied: ' + warning
        if (remotes.clientFor(hostId) !== client) return
        await remotes.connect(hostId)
        if (current())
          await selection.select({
            hostId,
            identity,
            projectId: session.project_id,
            sessionId: session.id,
          })
      } catch {
        state.notices[source] = confirmed
          ? 'Task forked, but it could not be opened. Check the task list.'
          : 'Could not confirm the fork. Check the task list before retrying.'
      } finally {
        queue.endExclusive(taskId)
        delete state.pending[source]
      }
    },
  }
}
