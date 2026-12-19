import { useEffect, useRef } from 'react'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { cleanupArchivedWorkspace, insideWorkspace } from './archive-cleanup'
import { isProjectlessPath } from './projectless'

type Terminal = {
  owner?: string
  exited: boolean
  cwd: string
  shell: { workingDirectory: string }
}

export function useArchiveCleanup(
  client: WakuClient | null,
  catalog: Extract<ResponsePayload, { type: 'taskState' }> | null,
  selected: string | null,
  terminals: readonly Terminal[],
  checkpoint: (id: string) => Promise<void>,
  report: (message: string) => void,
) {
  const queue = useRef(new Map<string, { receipt: AgentSession; projectPath: string }>())
  const state = useRef({ client, catalog, selected, terminals, checkpoint, report })
  state.current = { client, catalog, selected, terminals, checkpoint, report }
  const wake = useRef<() => void>(() => {})
  useEffect(() => {
    if (!client) return
    const owner = client
    let stopped = false
    let running = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const pending = queue.current
    function schedule(delay: number) {
      if (stopped || running || !pending.size) return
      if (timer !== undefined) clearTimeout(timer)
      timer = setTimeout(() => void drain(), delay)
    }
    async function drain() {
      if (stopped || running) return
      running = true
      try {
        for (const [id, entry] of [...pending]) {
          const { receipt, projectPath } = entry
          const current = () =>
            !stopped && state.current.client === client && pending.get(id) === entry
          if (!current()) continue
          const snapshot = state.current.catalog
          const row = snapshot?.sessions.find((task) => task.id === id)
          if (
            !snapshot ||
            !row ||
            row.archived_at !== receipt.archived_at ||
            row.metadata_revision !== receipt.metadata_revision
          ) {
            pending.delete(id)
            continue
          }
          const project = snapshot.projects.find((item) => item.id === row.project_id)
          const worktree = row.workspace?.kind === 'worktree' ? row.workspace : null
          if (
            !project ||
            project.path !== projectPath ||
            worktree?.adoptedBy ||
            worktree?.borrowed ||
            (!worktree && !isProjectlessPath(project.path, snapshot.projectlessRoot))
          ) {
            pending.delete(id)
            continue
          }
          const held = (ids: readonly string[], path: string) => {
            const { selected, terminals } = state.current
            return (
              (!!selected && ids.includes(selected)) ||
              terminals.some(
                (item) =>
                  !item.exited &&
                  ((item.owner && ids.includes(item.owner)) ||
                    insideWorkspace(item.cwd, path) ||
                    insideWorkspace(item.shell.workingDirectory, path)),
              )
            )
          }
          if (held([id], worktree?.path ?? project.path)) continue
          try {
            const done = await cleanupArchivedWorkspace(owner, receipt, {
              projectPath,
              current,
              held,
              checkpoint: state.current.checkpoint,
            })
            if (done && current()) {
              for (const [otherId, { receipt: other }] of pending) {
                if (
                  worktree
                    ? other.workspace?.kind === 'worktree' && other.workspace.path === worktree.path
                    : other.project_id === row.project_id
                )
                  pending.delete(otherId)
              }
            }
          } catch (cause) {
            if (!current()) continue
            pending.delete(id)
            state.current.report(
              cause instanceof Error ? cause.message : 'Could not archive the workspace.',
            )
          }
        }
      } finally {
        running = false
        schedule(30000)
      }
    }
    wake.current = () => schedule(100)
    return () => {
      stopped = true
      if (timer !== undefined) clearTimeout(timer)
      pending.clear()
    }
  }, [client])
  useEffect(() => {
    wake.current()
  }, [selected, terminals])
  return (tasks: readonly AgentSession[], undo: boolean) => {
    for (const task of tasks) {
      if (undo) queue.current.delete(task.id)
      else {
        const projectPath = state.current.catalog?.projects.find(
          (project) => project.id === task.project_id,
        )?.path
        if (projectPath) queue.current.set(task.id, { receipt: task, projectPath })
      }
    }
    wake.current()
  }
}
