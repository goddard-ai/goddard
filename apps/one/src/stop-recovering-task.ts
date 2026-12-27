import type { BackgroundWork } from './background-work'
import type { AgentSession, WakuClient } from '@waku/client'
import { stopTaskRecovery } from './recovery-stop'

/** A delayed attach must never cancel a task after its owning view changes. */
export async function stopOwnedTask(
  client: WakuClient, taskId: string, current: () => boolean, work?: BackgroundWork | null,
) {
  const check = () => {
    if (!client.connected || !current()) throw new Error('The daemon connection changed before Stop.')
  }
  check()
  const recovering = stopTaskRecovery(client, taskId)
  const attached = await client.request({ type: 'attachSession' }, taskId)
  check()
  if (attached.type === 'sessionRuntime' && !attached.runtimeId && recovering)
    return stopRecoveringTask(client, taskId, current)
  if (attached.type !== 'sessionRuntime' || !attached.runtimeId)
    throw new Error('The task has no active runtime.')
  if (work && !work.stopForeground(client, taskId, attached.runtimeId))
    throw new Error('The task runtime changed before Stop.')
  await stopAttachedRuntime(client, taskId, attached.runtimeId)
}

// The driver and its Computer Use helper have separate cancellation channels.
// Dispatch both against the same runtime before waiting for either acknowledgement.
export async function stopAttachedRuntime(client: WakuClient, taskId: string, runtimeId: string) {
  const [result, computer] = await Promise.all([
    client.request({ type: 'cancel' }, taskId, runtimeId),
    client.request({ type: 'cancelComputerUse' }, taskId, runtimeId),
  ])
  if (computer.type !== 'ack') throw new Error('The daemon did not acknowledge Computer Use stop.')
  if (result.type !== 'ack') throw new Error('The daemon did not acknowledge stop.')
}

/** Record Stop before acknowledging a recovery with no attached runtime. */
export async function stopRecoveringTask(
  client: WakuClient,
  taskId: string,
  current: () => boolean,
) {
  let connected = true
  const unsubscribe = client.subscribeConnectionState((state) => {
    if (state !== 'connected') connected = false
  })
  const check = () => {
    if (!connected || !client.connected || !current())
      throw new Error('The daemon connection changed.')
  }
  async function load(): Promise<AgentSession> {
    check()
    const result = await client.request({
      type: 'hydrateSession',
      sessionId: taskId,
    })
    check()
    if (result.type !== 'session' || result.session?.id !== taskId)
      throw new Error('The task is unavailable.')
    return result.session
  }
  try {
    const original = await load()
    const turn = original.turns.at(-1)
    if (
      !turn ||
      (turn.status !== 'running' &&
        !(
          turn.status === 'interrupted' &&
          (turn.interruption === 'daemon' || turn.interruption === 'you')
        ))
    )
      throw new Error('The task changed before Stop.')
    try {
      const result = await client.request(
        {
          type: 'stopLostTurn',
          turnId: turn.id,
          historyGeneration: original.history_generation ?? 0,
          metadataRevision: original.metadata_revision ?? 0,
        },
        taskId,
        undefined,
        { timeoutMs: 5000 },
      )
      check()
      if (
        result.type !== 'session' ||
        result.session?.id !== taskId ||
        result.session.turns.at(-1)?.id !== turn.id ||
        result.session.turns.at(-1)?.interruption !== 'you'
      )
        throw new Error('The daemon did not confirm Stop.')
      return
    } catch (cause) {
      check()
      // A lost acknowledgement may already have recorded the exact Stop.
      const latest = await load()
      const last = latest.turns.at(-1)
      if (
        last?.id !== turn.id ||
        (latest.history_generation ?? 0) !==
          (original.history_generation ?? 0) ||
        (latest.metadata_revision ?? 0) !== (original.metadata_revision ?? 0)
      )
        throw new Error('The task changed before Stop.')
      if (last.status === 'interrupted' && last.interruption === 'you') return
      const attached = await client.request(
        { type: 'attachSession' },
        taskId,
        undefined,
        { timeoutMs: 5000 },
      )
      check()
      if (attached.type !== 'sessionRuntime' || !attached.runtimeId) throw cause
      const result = await client.request(
        {
          type: 'cancelRecoveryTurn',
          turnId: turn.id,
          historyGeneration: original.history_generation ?? 0,
          metadataRevision: original.metadata_revision ?? 0,
        },
        taskId,
        attached.runtimeId,
        { timeoutMs: 5000 },
      )
      check()
      if (result.type !== 'ack')
        throw new Error('The daemon did not acknowledge Stop.')
    }
  } finally {
    unsubscribe()
  }
}
