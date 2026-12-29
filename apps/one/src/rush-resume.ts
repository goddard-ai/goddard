import { sameSessionRuntimeOptions, type AgentSession, type WakuClient } from '@waku/client'
import { continueState, parkedContinue } from './continue-turn'
import { registerRecoveryStop } from './recovery-stop'

export type RushRuntime = {
  runtimeId: string
  turnId: string
  current: () => boolean
  ownsConnection?: () => boolean
  resume: (session: AgentSession, check: () => void) => Promise<void>
}

// The runtime may outlive the turn. Only cancel the exact provider turn
// observed before the catalog lookup, using the daemon's guarded Stop.
export async function resumeRush(
  client: WakuClient,
  promoted: AgentSession,
  runtime: RushRuntime,
  enabled: () => boolean,
) {
  const turn = promoted.turns.at(-1)
  if (
    promoted.status !== 'working' ||
    promoted.quarantined ||
    promoted.service_tier !== 'fast' ||
    turn?.status !== 'running' ||
    !turn.provider_turn_started ||
    turn.id !== runtime.turnId ||
    !enabled() ||
    !runtime.current()
  )
    return
  let stopped = false
  const unbind = registerRecoveryStop(client, (id) => {
    if (id === promoted.id) stopped = true
    // No lost-runtime recovery to settle here.
    return false
  })
  const unsubscribe = client.subscribeConnectionState((state) => {
    if (state !== 'connected') stopped = true
  })
  const check = () => {
    if (runtime.ownsConnection && !runtime.ownsConnection()) stopped = true
    if (stopped || !client.connected) throw new Error('Rush resume cancelled.')
  }
  const read = async () => {
    check()
    const result = await client.request({ type: 'hydrateSession', sessionId: promoted.id })
    check()
    const task = result.type === 'session' && result.session
    if (
      !task ||
      task.id !== promoted.id ||
      task.project_id !== promoted.project_id ||
      JSON.stringify(task.workspace ?? { kind: 'local' }) !==
        JSON.stringify(promoted.workspace ?? { kind: 'local' }) ||
      task.archived_at != null ||
      task.quarantined ||
      !!task.incognito !== !!promoted.incognito ||
      (task.history_generation ?? 0) !== (promoted.history_generation ?? 0) ||
      task.turns.at(-1)?.id !== turn.id ||
      !sameSessionRuntimeOptions(promoted, task)
    )
      return
    return task
  }
  try {
    const task = await read()
    const latest = task?.turns.at(-1)
    if (
      !task ||
      task.status !== 'working' ||
      latest?.status !== 'running' ||
      !latest.provider_turn_started ||
      task.queued_messages?.some(parkedContinue) ||
      !runtime.current() ||
      !enabled()
    )
      return
    check()
    const ack = await client.request(
      {
        type: 'cancelRecoveryTurn',
        turnId: turn.id,
        historyGeneration: task.history_generation ?? 0,
        metadataRevision: task.metadata_revision ?? 0,
      },
      task.id,
      runtime.runtimeId,
    )
    check()
    if (ack.type !== 'ack') throw new Error('Rush interruption was not acknowledged.')
    // Clearing the badge leaves fast service enabled. Once interrupted, finish
    // the handoff even if the user switches tasks. Explicit Stop still wins.
    for (const delay of [0, 100, 250, 500, 1000, 2000, 4000]) {
      if (delay) await new Promise<void>((resolve) => setTimeout(resolve, delay))
      const settled = await read()
      const last = settled?.turns.at(-1)
      if (!settled || !last?.provider_turn_started) return
      if (last.status === 'running' && settled.status === 'working') continue
      if (
        last.status !== 'interrupted' ||
        last.interruption !== 'you' ||
        settled.queued_messages?.some(parkedContinue)
      )
        return
      if (continueState(settled) !== 'ready') continue
      check()
      await runtime.resume(settled, check)
      return
    }
    throw new Error('Rush interruption is still pending.')
  } catch (error) {
    if (!stopped) throw error
  } finally {
    unsubscribe()
    unbind()
  }
}
