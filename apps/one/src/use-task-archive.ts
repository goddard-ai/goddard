import { useEffect, useRef, useState } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import { archiveTask, undoTaskArchive, type ArchiveWarning } from './task-archive'

export function useTaskArchive(
  client: WakuClient | null,
  clientId: string,
  generation: () => number,
  cleanup: { record(task: AgentSession, undo: boolean): void; finishBatch(): void },
  finish: (saved: AgentSession[], undo: boolean) => void,
) {
  const owner = useRef(client)
  owner.current = client
  const pending = useRef(false)
  const [working, setWorking] = useState(false)
  const [receipts, setReceipts] = useState<AgentSession[]>([])
  const [failure, setFailure] = useState('')
  const [warning, setWarning] = useState<ArchiveWarning | null>(null)
  const answer = useRef<((accepted: boolean) => void) | null>(null)
  const completed = useRef(finish)
  completed.current = finish
  function respond(accepted: boolean) {
    answer.current?.(accepted)
    answer.current = null
    setWarning(null)
  }
  useEffect(() => {
    owner.current = client
    setWarning(null)
    setWorking(false)
    setFailure('')
    pending.current = false
    return () => {
      owner.current = null
      answer.current?.(false)
      answer.current = null
    }
  }, [client])

  async function run(tasks: readonly AgentSession[], undo = false) {
    if (!client || !client.connected || pending.current || !tasks.length) return
    pending.current = true
    setWorking(true)
    setFailure('')
    const saved: AgentSession[] = []
    const failures: string[] = []
    const context = {
      client,
      clientId,
      generation,
      current: () => owner.current === client,
      confirm: (prompt: ArchiveWarning) =>
        new Promise<boolean>((resolve) => {
          answer.current = resolve
          setWarning(prompt)
        }),
    }
    try {
      for (const task of tasks) {
        if (!context.current() || !client.connected) break
        try {
          const result = undo
            ? await undoTaskArchive(context, task)
            : await archiveTask(context, task)
          if (result && context.current()) {
            saved.push(result)
            cleanup.record(result, undo)
          }
        } catch (error) {
          failures.push(error instanceof Error ? error.message : 'Could not update the archive.')
        }
      }
    } finally {
      if (context.current()) {
        pending.current = false
        setWorking(false)
        if (saved.length) {
          if (undo)
            setReceipts((current) =>
              current.filter((task) => !saved.some((row) => row.id === task.id)),
            )
          else setReceipts(saved)
        }
        setFailure([...new Set(failures)].join(' '))
        completed.current(saved, undo)
        cleanup.finishBatch()
      }
    }
  }
  return {
    working,
    warning,
    respond,
    failure,
    dismissFailure: () => setFailure(''),
    archive: (tasks: readonly AgentSession[]) => void run(tasks),
    undo: receipts.length && !working && client ? () => void run(receipts, true) : undefined,
  }
}
