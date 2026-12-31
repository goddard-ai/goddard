import type { RosterArchive } from './roster-archive'
import type { RemoteArchive } from './remote-archive'
import { useEffect, useMemo, useRef, useState } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import { archiveCheckout, createArchiveBatch, remainingArchiveReceipts } from './archive-batch'
import {
  archiveTask,
  sweepTask,
  undoTaskArchive,
  type ArchiveChoice,
  type ArchiveWarning,
  type ArchiveContext,
} from './task-archive'

export function useTaskArchive(
  client: WakuClient | null,
  sessions: readonly AgentSession[] | undefined,
  archiveToastVisible: boolean,
  daemon: string,
  clientId: string,
  generation: () => number,
  queue: ArchiveContext['queue'],
  cleanup: {
    record(task: AgentSession, undo: boolean, committedOnly: boolean): void
    recordSweep(task: AgentSession): void
    finishBatch(): void
  },
  finish: (saved: AgentSession[], undo: boolean, remote: RemoteArchive | undefined, sweep: boolean, count: number) => void,
) {
  const batch = useMemo(() => createArchiveBatch(), [client])
  const owner = useRef<typeof batch | null>(batch)
  owner.current = batch
  const pending = useRef(false)
  const [inspection, setInspection] = useState<object | null>(null)
  useEffect(() => {
    if (!inspection) return
    const timer = setTimeout(() => setInspection(current => current === inspection ? null : current), 2500)
    return () => clearTimeout(timer)
  }, [inspection])
  const [working, setWorking] = useState(false)
  const [failure, setFailure] = useState('')
  const [warning, setWarning] = useState<(ArchiveWarning & { checkout: string | null }) | null>(
    null,
  )
  const completed = useRef(finish)
  completed.current = finish
  function respond(accepted: ArchiveChoice) {
    if (owner.current === batch && batch.respond(warning, accepted)) setWarning(null)
  }
  useEffect(() => {
    owner.current = batch
    setWarning(null)
    setInspection(null)
    setWorking(false)
    setFailure('')
    pending.current = false
    return () => {
      owner.current = null
      batch.close()
    }
  }, [batch])

  async function run(
    tasks: readonly AgentSession[],
    action: 'archive' | 'restore' | 'undo' = 'archive',
    remote?: RemoteArchive,
    sweepDays?: { days: number | null },
    roster?: RosterArchive,
    before?: () => Promise<void>,
  ) {
    if (owner.current !== batch || !client || !client.connected || pending.current || !tasks.length)
      return
    const undo = action !== 'archive'
    pending.current = true
    setWorking(true)
    setFailure('')
    const saved: AgentSession[] = []
    const failures: string[] = []
    const context = {
      client,
      daemon,
      clientId,
      generation,
      current: () => owner.current === batch,
      inspecting: (active: boolean) => {
        if (owner.current === batch) setInspection(active ? {} : null)
      },
      confirm: (prompt: ArchiveWarning) => {
        const warning = { ...prompt, checkout: archiveCheckout(prompt.task, !!remote) }
        setWarning(warning)
        return batch.confirm(warning)
      },
    }
    try {
      if (before) await before()
      for (const task of tasks) {
        if (!context.current() || !client.connected) break
        try {
          let committedOnly = false
          const operation = action === 'undo' ? batch.remoteFor(task) : remote
          if (operation?.identity !== remote?.identity) throw new Error('The archive owner changed.')
          const result = operation
            ? await operation(task, undo, context.confirm, context.current, (message) => {
                if (context.current()) setFailure(message)
              }, context.inspecting, roster)
            : undo
              ? await undoTaskArchive(context, task)
              : sweepDays
                ? await sweepTask(context, task, sweepDays.days)
                : await archiveTask(
                    {
                      ...context,
                      queue,
                      committedOnly: () => {
                        committedOnly = true
                      },
                    },
                    task,
                    roster,
                  )
          if (result && context.current()) {
            saved.push(result)
            if (!remote && !result.boss_managed) {
              if (sweepDays) cleanup.recordSweep(result)
              else cleanup.record(result, undo, committedOnly)
            }
          }
        } catch (error) {
          failures.push(error instanceof Error ? error.message : 'Could not update the archive.')
        }
      }
    } catch (error) {
      failures.push(error instanceof Error ? error.message : 'Could not update the archive.')
    } finally {
      if (context.current()) {
        pending.current = false
        if (!sweepDays) {
          if (undo) batch.forget(saved, remote?.identity)
          else batch.record(saved, remote, failure ? [] : visibleReceipts.current)
        }
        setWorking(false)
        setFailure([...new Set(failures)].join(' '))
        completed.current(saved, undo, remote, !!sweepDays, batch.receipts.length)
        if (!remote) cleanup.finishBatch()
      }
    }
    return saved.length && context.current() ? saved : undefined
  }
  const recorded = batch.receipts
  const remoteOwner = batch.remoteOwner
  const catalog = remoteOwner ? remoteOwner.sessions() : sessions
  const receipts = useMemo(() => remainingArchiveReceipts(recorded, catalog), [recorded, catalog])
  // Confirmation can outlive the previous notification or a catalog refresh.
  const visibleReceipts = useRef<readonly AgentSession[]>([])
  visibleReceipts.current = archiveToastVisible && !failure ? receipts : []
  return {
    working,
    preparing: !!inspection,
    warning,
    respond,
    failure,
    dismissFailure: () => setFailure(''),
    restore: (task: AgentSession, remote?: RemoteArchive) => run([task], 'restore', remote),
    forgetRemoved(task: AgentSession, identity?: object) {
      batch.forget([task], identity)
      if (!identity) cleanup.record(task, true, false)
    },
    archiveRoster: (task: AgentSession, scope: RosterArchive, remote?: RemoteArchive, before?: () => Promise<void>) =>
      run([task], 'archive', remote, undefined, scope, before),
    archiveRemote: (task: AgentSession, remote: RemoteArchive) => run([task], 'archive', remote),
    sweepRemote: (task: AgentSession, remote: RemoteArchive, days: number | null) =>
      run([task], 'archive', remote, { days }),
    archive: (tasks: readonly AgentSession[]) => void run(tasks),
    sweep: (tasks: readonly AgentSession[], days: number | null) =>
      void run(tasks, 'archive', undefined, { days }),
    receipts,
    undo:
      receipts.length && !working && client
        ? async () => {
            if (recorded !== batch.receipts) return
            const saved = await run(receipts, 'undo', remoteOwner)
            if (saved) return { saved, remoteOwner, requested: receipts.length }
          }
        : undefined,
  }
}
