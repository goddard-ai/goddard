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
  daemon: string,
  clientId: string,
  generation: () => number,
  queue: ArchiveContext['queue'],
  cleanup: {
    record(task: AgentSession, undo: boolean, committedOnly: boolean): void
    recordSweep(task: AgentSession): void
    finishBatch(): void
  },
  finish: (saved: AgentSession[], undo: boolean, remote: boolean, sweep: boolean) => void,
) {
  const batch = useMemo(() => createArchiveBatch(), [client])
  const owner = useRef<typeof batch | null>(batch)
  owner.current = batch
  const receiptOwner = useRef<RemoteArchive | undefined>(undefined)
  const pending = useRef(false)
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
    undo = false,
    remote?: RemoteArchive,
    sweepDays?: { days: number | null },
  ) {
    if (owner.current !== batch || !client || !client.connected || pending.current || !tasks.length)
      return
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
      confirm: (prompt: ArchiveWarning) => {
        const warning = { ...prompt, checkout: archiveCheckout(prompt.task, !!remote) }
        setWarning(warning)
        return batch.confirm(warning)
      },
    }
    try {
      for (const task of tasks) {
        if (!context.current() || !client.connected) break
        try {
          let committedOnly = false
          const result = remote
            ? await remote(task, undo, context.confirm, context.current, (message) => {
                if (context.current()) setFailure(message)
              })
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
                  )
          if (result && context.current()) {
            saved.push(result)
            if (!remote) {
              if (sweepDays) cleanup.recordSweep(result)
              else cleanup.record(result, undo, committedOnly)
            }
          }
        } catch (error) {
          failures.push(error instanceof Error ? error.message : 'Could not update the archive.')
        }
      }
    } finally {
      if (context.current()) {
        pending.current = false
        if (!sweepDays) {
          if (saved.length && !undo) receiptOwner.current = remote
          // Settings can restore a task unrelated to the last sidebar batch.
          // A matching UUID on another daemon must keep its undo receipt.
          if (!undo || remote?.identity === receiptOwner.current?.identity)
            batch.finish(saved, undo)
        }
        setWorking(false)
        setFailure([...new Set(failures)].join(' '))
        completed.current(saved, undo, !!remote, !!sweepDays)
        if (!remote) cleanup.finishBatch()
      }
    }
    return saved.length && context.current() ? saved : undefined
  }
  const recorded = batch.receipts
  const remoteOwner = receiptOwner.current
  const catalog = remoteOwner ? remoteOwner.sessions() : sessions
  const receipts = useMemo(() => remainingArchiveReceipts(recorded, catalog), [recorded, catalog])
  return {
    working,
    warning,
    respond,
    failure,
    dismissFailure: () => setFailure(''),
    restore: (task: AgentSession, remote?: RemoteArchive) => run([task], true, remote),
    forgetRemoved(task: AgentSession, identity?: object) {
      if (receiptOwner.current?.identity === identity) batch.finish([task], true)
      if (!identity) cleanup.record(task, true, false)
    },
    archiveRemote: (task: AgentSession, remote: RemoteArchive) => run([task], false, remote),
    sweepRemote: (task: AgentSession, remote: RemoteArchive, days: number | null) =>
      run([task], false, remote, { days }),
    archive: (tasks: readonly AgentSession[]) => void run(tasks),
    sweep: (task: AgentSession, days: number | null) =>
      void run([task], false, undefined, { days }),
    receipts,
    undo:
      receipts.length && !working && client
        ? async () => {
            if (recorded !== batch.receipts || receiptOwner.current !== remoteOwner) return
            const saved = await run(receipts, true, remoteOwner)
            if (saved) return { saved, remoteOwner, requested: receipts.length }
          }
        : undefined,
  }
}
