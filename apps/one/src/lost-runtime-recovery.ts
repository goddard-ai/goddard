import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { registerRecoveryStop } from './recovery-stop'
import { resumeLostTask } from './resume-lost-task'
import type { RecoveryDispatchJournal } from './recovery-dispatch-journal'
import { registerMissingRuntime } from './missing-runtime'
import { watchBackgroundRuntimes } from './background-runtime-watch'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
type Wait = (ms: number) => Promise<void>
const wait: Wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const busy = (task: AgentSession) =>
  ['connecting', 'working', 'waiting', 'background'].includes(task.status)

type Recovery = { connection: number; stopped: boolean; turnId?: string }

/** Recover ordinary tasks independently for each daemon owner. */
export function createLostRuntimeRecovery(delay: Wait = wait, watchIntervalMs = 15_000) {
  const attempts = new Map<string, number>()
  const stoppedTurns = new Map<string, string>()
  const running = new Map<string, Recovery>()
  const reported = new Set<string>()
  let connection = 0
  let observation = 0
  let binding: { client: WakuClient; unbind: () => void } | undefined
  let capability: { client: WakuClient; result: Promise<boolean> } | undefined
  let watcher: ReturnType<typeof watchBackgroundRuntimes> | undefined
  let latest: {
    client: WakuClient
    catalog: Catalog
    current: () => boolean
    changed: () => void
    unconfirmed: (task: AgentSession, dismiss?: () => void) => void
    journal?: RecoveryDispatchJournal | null
  } | undefined

  function disconnect() {
    connection++
    watcher?.stop()
    watcher = undefined
    binding?.unbind()
    binding = undefined
    capability = undefined
    latest = undefined
  }

  function bind(client: WakuClient) {
    if (binding?.client === client) return
    binding?.unbind()
    watcher?.stop()
    const epoch = connection
    watcher = watchBackgroundRuntimes({
      intervalMs: watchIntervalMs,
      targets: () => {
        const state = latest
        if (connection !== epoch || !state || state.client !== client ||
            !client.connected || !state.current()) return []
        return state.catalog.sessions.filter((task) =>
          !task.incognito && !task.boss_managed && !task.side_chat_of &&
          task.archived_at == null && busy(task) && running.get(task.id)?.connection !== epoch,
        ).map((task) => task.id)
      },
      probe: async (id) => {
        const result = await client.request({ type: 'attachSession' }, id, undefined, {
          timeoutMs: 5000,
        })
        if (result.type !== 'sessionRuntime') throw new Error('Invalid task attachment.')
        return Boolean(result.runtimeId)
      },
      missing: (id) => {
        const state = latest
        if (state?.client === client && state.current())
          observe(client, state.catalog, false, state.current, state.changed,
            state.unconfirmed, state.journal, id)
      },
    })
    const unbindStop = registerRecoveryStop(client, (id) => {
      const work = running.get(id)
      if (!work || work.connection !== connection) return false
      work.stopped = true
      stoppedTurns.set(id, work.turnId ?? '*')
      return true
    })
    const unbindMissing = registerMissingRuntime(client, (id) => {
      const state = latest
      if (!state || state.client !== client || !state.current()) return
      observe(
        client, state.catalog, false, state.current, state.changed,
        state.unconfirmed, state.journal, id,
      )
    })
    binding = {
      client,
      unbind: () => {
        unbindStop()
        unbindMissing()
      },
    }
  }

  function canResume(client: WakuClient) {
    if (capability?.client === client) return capability.result
    const result = client
      .request({ type: 'checkLostTurnRecovery' }, undefined, undefined, {
        timeoutMs: 3000,
      })
      .then((response) => response.type === 'ack')
      .catch(() => false)
    capability = { client, result }
    return result
  }

  function observe(
    client: WakuClient,
    catalog: Catalog,
    fresh: boolean,
    current: () => boolean,
    changed: () => void,
    unconfirmed: (task: AgentSession, dismiss?: () => void) => void = () => {},
    journal?: RecoveryDispatchJournal | null,
    target?: string,
  ) {
    bind(client)
    latest = {
      client,
      catalog,
      current,
      changed,
      unconfirmed,
      journal: fresh ? journal : latest?.client === client ? latest.journal : null,
    }
    const observed = ++observation
    const epoch = connection
    const connected = () => connection === epoch && current()
    const ids = new Set(catalog.sessions.map((task) => task.id))
    for (const id of attempts.keys()) if (!ids.has(id)) attempts.delete(id)
    for (const id of stoppedTurns.keys())
      if (!ids.has(id)) stoppedTurns.delete(id)
    // A completed turn resets the desktop's consecutive restart budget.
    for (const task of catalog.sessions) {
      if (task.incognito || busy(task) || !attempts.has(task.id)) continue
      const previousAttempts = attempts.get(task.id)
      void client
        .request({ type: 'hydrateSession', sessionId: task.id })
        .then((response) => {
          if (
            connected() &&
            observation === observed &&
            attempts.get(task.id) === previousAttempts &&
            response.type === 'session' &&
            response.session?.turns.at(-1)?.status === 'completed'
          )
            attempts.delete(task.id)
        })
        .catch(() => {})
    }
    if (!fresh && !target) return
    journal = latest.journal
    function report(task: AgentSession, id: string) {
      const key = JSON.stringify([task.id, id])
      if (reported.has(key)) return
      reported.add(key)
      unconfirmed(task, () => {
        journal!.clear(task.id, id)
        reported.delete(key)
      })
    }
    let storageFailed = false
    for (const task of catalog.sessions) {
      if (target && task.id !== target) continue
      if (!task.incognito && journal) {
        try {
          const pending = journal.read(task.id)
          if (pending) {
            report(task, pending)
            continue
          }
        } catch {
          if (!storageFailed) unconfirmed(task)
          storageFailed = true
          continue
        }
      }

      if (
        task.incognito ||
        task.boss_managed ||
        task.side_chat_of ||
        task.archived_at != null ||
        !busy(task)
      )
        continue
      if (running.get(task.id)?.connection === epoch) continue
      const work: Recovery = { connection: epoch, stopped: false }
      running.set(task.id, work)
      void recover(task.id, work)
        .catch(() => {})
        .finally(() => {
          if (running.get(task.id) === work) running.delete(task.id)
        })
    }

    async function recover(id: string, work: Recovery) {
      for (let attempt = 0; attempt < 4; attempt++) {
        if (!connected()) return
        const attached = await client.request(
          { type: 'attachSession' },
          id,
          undefined,
          { timeoutMs: 5000 },
        )
        if (!connected()) return
        if (attached.type !== 'sessionRuntime')
          throw new Error('Invalid task attachment.')
        if (attached.runtimeId) return
        if (attempt < 3) await delay(250)
      }
      if (!connected()) return
      const loaded = await client.request({
        type: 'hydrateSession',
        sessionId: id,
      })
      if (!connected() || loaded.type !== 'session' || !loaded.session) return
      const task = loaded.session
      const turn = task.turns.at(-1)
      if (
        task.id !== id ||
        task.incognito ||
        task.boss_managed ||
        task.side_chat_of ||
        task.archived_at != null ||
        !busy(task) ||
        !turn ||
        turn.status !== 'running'
      )
        return
      if (journal === null) {
        unconfirmed(task)
        return
      }
      work.turnId = turn.id
      if (work.stopped || stoppedTurns.get(id) === '*')
        stoppedTurns.set(id, turn.id)
      const eligible =
        turn.provider_turn_started &&
        Boolean(task.provider_cursor) &&
        stoppedTurns.get(id) !== turn.id &&
        (attempts.get(id) ?? 0) < 3
      const resumePlanned =
        eligible &&
        (await canResume(client)) &&
        !work.stopped &&
        stoppedTurns.get(id) !== turn.id
      if (!connected()) return
      const result = await client.request(
        {
          type: 'settleLostTurn',
          turnId: turn.id,
          historyGeneration: task.history_generation ?? 0,
          metadataRevision: task.metadata_revision ?? 0,
          ...(resumePlanned ? { resumePlanned: true } : {}),
        },
        id,
        undefined,
        { timeoutMs: 5000 },
      )
      if (result.type !== 'session' || result.session?.id !== id) return
      try {
        if (
          resumePlanned &&
          connected() &&
          !work.stopped &&
          stoppedTurns.get(id) !== turn.id
        ) {
          attempts.set(id, (attempts.get(id) ?? 0) + 1)
          let dispatched = false
          let record: string | undefined
          try {
            await resumeLostTask(
              client,
              result.session,
              () =>
                connected() && !work.stopped && stoppedTurns.get(id) !== turn.id,
              () => {
                if (journal === null) throw new Error('Task recovery storage is unavailable.')
                record = journal?.begin(id)
                dispatched = true
              },
            )
            if (record) journal!.clear(id, record)
          } catch {
            if ((connected() || dispatched) && !work.stopped && stoppedTurns.get(id) !== turn.id) {
              if (record) report(result.session, record)
              else unconfirmed(result.session)
            }
          }
        }
      } finally {
        if (connected()) changed()
      }
    }
  }

  return { observe, disconnect }
}
