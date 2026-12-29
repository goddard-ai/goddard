import { proxy, readonly } from 'onyxia/valtio'
import type { createRemoteDaemons } from './remote-daemons'
import type { createRemoteTaskSelection } from './remote-task-selection'
import type { createRemoteFollowUps } from './remote-follow-ups'
import { findRecordedFork, forkResponse, foundForkNotice } from './response-fork'
import type { ForkRecoveryActions } from './fork-recovery'

export function createRemoteForks(
  remotes: ReturnType<typeof createRemoteDaemons>,
  selection: ReturnType<typeof createRemoteTaskSelection>,
  followUps: ReturnType<typeof createRemoteFollowUps>,
) {
  const state = proxy({
    pending: {} as Record<string, boolean>,
    checking: {} as Record<string, boolean>,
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
    clearNotice(identity: object, taskId: string) {
      delete state.notices[key(identity, taskId)]
    },
    async check(
      hostId: string,
      identity: object,
      taskId: string,
      marker: string,
      recovery: { matches(marker: string): boolean },
      visiting?: () => boolean,
    ) {
      const client = remotes.clientFor(hostId)
      const source = key(identity, taskId)
      if (!client?.connected || state.pending[source] || state.checking[source] ||
          remotes.identityFor(hostId) !== identity) return
      const visit = visiting ?? selection.captureVisit(hostId, taskId, client)
      let disconnected = false
      const unsubscribe = client.subscribeConnectionState((next) => {
        if (next !== 'connected') disconnected = true
      })
      const current = () => {
        try {
          return !disconnected && client.connected && visit() &&
            remotes.identityFor(hostId) === identity && remotes.clientFor(hostId) === client &&
            recovery.matches(marker)
        } catch {
          return false
        }
      }
      if (!current()) { unsubscribe(); return }
      state.checking[source] = true
      try {
        const found = await findRecordedFork(client, taskId, marker)
        if (!current()) return
        state.notices[source] = found
          ? foundForkNotice(found)
          : 'No matching fork was found yet; it may still be running.'
        if (found) void remotes.connect(hostId).catch(() => {})
      } catch (error) {
        if (current()) state.notices[source] = error instanceof Error ? error.message : 'Could not check the fork.'
      } finally {
        unsubscribe()
        delete state.checking[source]
      }
    },
    async fork(
      hostId: string,
      identity: object,
      taskId: string,
      target: Parameters<typeof forkResponse>[2],
      recovery: ForkRecoveryActions,
      rush?: {
        current: () => boolean
        open: (task: { id: string; project_id: string }) => Promise<boolean>
      },
    ) {
      const client = remotes.clientFor(hostId)
      const source = key(identity, taskId)
      if (!client || state.pending[source] || remotes.identityFor(hostId) !== identity) return
      const visit = rush?.current ?? selection.captureVisit(hostId, taskId, client)
      const initial = remotes.state.hosts[hostId]?.catalog
      const initialTask =
        initial && 'type' in initial
          ? initial.sessions.find((item) => item.id === taskId)
          : undefined
      if (!initialTask) return
      const initialPrivate = !!initialTask.incognito
      const current = () => {
        const catalog = remotes.state.hosts[hostId]?.catalog
        const task =
          catalog && 'type' in catalog
            ? catalog.sessions.find((item) => item.id === taskId)
            : undefined
        return visit() && remotes.identityFor(hostId) === identity &&
          remotes.clientFor(hostId) === client && !!task && !!task.incognito === initialPrivate
      }
      if (!current()) return
      const queue = followUps.watch(hostId, identity, taskId)
      if (!queue || !queue.allowsComposerSend(taskId, client) || !queue.beginExclusive(taskId, 'fork')) {
        state.notices[source] = 'Wait for the current task operation before forking.'
        return
      }
      state.pending[source] = true
      delete state.notices[source]
      let confirmed = false
      let receipt: string | undefined
      try {
        const catalog = remotes.state.hosts[hostId]?.catalog
        const task =
          catalog && 'type' in catalog
            ? catalog.sessions.find((item) => item.id === taskId)
            : undefined
        const cwd =
          task?.workspace?.kind === 'worktree'
            ? task.workspace.path
            : catalog?.projects.find((item) => item.id === task?.project_id)?.path
        const { session, warning } = await forkResponse(
          client,
          taskId,
          target,
          current,
          cwd,
          () => (receipt = recovery.begin()),
        )
        confirmed = true
        if (receipt) recovery.clear(receipt)
        if (remotes.identityFor(hostId) !== identity) return
        if (warning)
          state.notices[key(identity, session.id)] =
            'Task forked, but its checkpoints could not all be copied: ' + warning
        if (remotes.clientFor(hostId) !== client) return
        await remotes.connect(hostId)
        if (!current()) return
        if (rush) {
          if (!(await rush.open(session)) && current())
            state.notices[source] = 'Task forked, but it could not be opened. Check the task list.'
        } else {
          await selection.select({
            hostId,
            identity,
            projectId: session.project_id,
            sessionId: session.id,
          })
        }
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
