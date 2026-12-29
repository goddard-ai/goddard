import type { AgentSession } from '@waku/client'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { continuePrompt } from './continue-turn'
import { registerRecoveryStop } from './recovery-stop'
import { promoteRush } from './rush'
import { sendRemotePrompt } from './send-prompt'

type Row = ReturnType<RemoteWorkspace['catalogs']['remoteSidebarTasks']>[number]
export type RemoteRushTarget = Row['target']

export function remoteRushKey(target: RemoteRushTarget) {
  return JSON.stringify([target.hostId, target.sessionId])
}

// Navigation IDs are stable across host edits. Rush belongs to the original
// connection identity even if a replacement catalog has identical task IDs.
export function remoteRushIds(rows: Row[], owners: ReadonlyMap<string, object>) {
  const ids = new Set<string>()
  if (owners.size)
    for (const { target } of rows) {
      const id = remoteRushKey(target)
      if (owners.get(id) === target.identity) ids.add(id)
    }
  return ids
}

export async function promoteRemoteRush(
  workspace: RemoteWorkspace,
  target: RemoteRushTarget,
  task: AgentSession,
  mounted: () => boolean,
  enabled: () => boolean,
) {
  const { catalogs, remotes } = workspace
  const { hostId, identity, sessionId, projectId } = target
  const client = catalogs.clientFor(hostId)
  if (!client?.connected || task.id !== sessionId || task.project_id !== projectId) return
  let stopped = false
  const owner = () =>
    mounted() &&
    catalogs.identityFor(hostId) === identity &&
    catalogs.clientFor(hostId) === client &&
    client.connected
  if (!owner() || !enabled()) return
  const current = () => !stopped && owner() && enabled()
  const unbind = registerRecoveryStop(client, (id) => {
    if (id === sessionId) stopped = true
    return false
  })
  const unsubscribe = client.subscribeConnectionState((state) => {
    if (state !== 'connected') stopped = true
  })
  try {
    const { selection } = catalogs
    const visiting = selection.captureVisit(hostId, sessionId, client)
    const live = selection.live
    const runtimeId = visiting() && live.taskId === sessionId ? live.runtimeId : null
    const turnId = live.live?.session.turns.at(-1)?.id
    const queue =
      runtimeId && turnId ? await catalogs.followUps.watchReady(hostId, identity, sessionId) : null
    if (!current()) return
    await promoteRush(
      client,
      task,
      current,
      runtimeId && turnId && queue
        ? {
            ownsConnection: owner,
            runtimeId,
            turnId,
            current: () =>
              visiting() &&
              live.taskId === sessionId &&
              live.runtimeId === runtimeId &&
              live.live?.session.turns.at(-1)?.id === turnId &&
              queue.allowsComposerSend(sessionId, client),
            async resume(session, check) {
              const checkOwner = () => {
                check()
                if (!owner() || !queue.allowsComposerSend(sessionId, client))
                  throw new Error('The remote task changed before Rush could resume.')
              }
              checkOwner()
              await sendRemotePrompt(
                client,
                session,
                continuePrompt,
                async () => {
                  checkOwner()
                  if (visiting()) await live.open(client, session)
                },
                [],
                undefined,
                checkOwner,
                undefined,
                undefined,
                true,
              )
              if (owner() && visiting()) void selection.transcript.retry(client)
            },
          }
        : undefined,
    )
  } finally {
    unsubscribe()
    unbind()
    if (owner()) void remotes.connect(hostId).catch(() => {})
  }
}
