import { createArchiveCleanupJournal } from './archive-cleanup-journal'
import { useEffect, useRef } from 'react'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { cleanupArchivedWorkspace, cleanupSweptWorkspace, insideWorkspace } from './archive-cleanup'
import { isProjectlessPath } from './projectless'
import { savedTerminalLayoutUses } from './terminal-layout'

type Terminal = {
  remote?: object
  deferred?: boolean
  owner?: string
  exited: boolean
  cwd: string
  shell: { workingDirectory: string }
}

export function useArchiveCleanup(
  scope: string,
  daemon: string,
  client: WakuClient | null,
  catalog: Extract<ResponsePayload, { type: 'taskState' }> | null,
  selected: string | null,
  terminals: readonly Terminal[],
  terminalStorage: Storage | null | undefined,
  checkpoint: (id: string) => Promise<void>,
  report: (message: string) => void,
) {
  const journalRef = useRef<ReturnType<typeof createArchiveCleanupJournal> | null>(null)
  const catalogReady = catalog !== null
  const state = useRef({
    client,
    catalog,
    selected,
    terminals,
    terminalStorage,
    checkpoint,
    report,
  })
  state.current = { client, catalog, selected, terminals, terminalStorage, checkpoint, report }
  const wake = useRef<() => void>(() => {})
  const recover = useRef<() => void>(() => {})
  useEffect(() => {
    const snapshotAtMount = state.current.catalog
    if (!client || !snapshotAtMount) return
    let storage: Storage | null = null
    try {
      storage = globalThis.localStorage ?? null
    } catch {}
    const journal = createArchiveCleanupJournal(storage, scope)
    journalRef.current = journal
    let awaitingCatalog = false
    try {
      awaitingCatalog = journal.recover(snapshotAtMount)
    } catch {
      state.current.report('Could not read the archive cleanup journal.')
    }
    function forget(id: string) {
      try {
        journal.forget(id)
      } catch {
        state.current.report('Could not update the archive cleanup journal.')
      }
    }
    const owner = client
    let stopped = false
    let running = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const pending = journal.pending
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
          // The catalog may still predate the acknowledged retirement intent.
          // Wait for it to catch up instead of discarding the durable receipt.
          if (row && (row.metadata_revision ?? 0) < (receipt.metadata_revision ?? 0)) continue
          if (
            !snapshot ||
            !row ||
            row.archived_at !== receipt.archived_at ||
            (entry.retirement === 'sweep' && row.dormant_at !== receipt.dormant_at) ||
            row.metadata_revision !== receipt.metadata_revision
          ) {
            forget(id)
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
            forget(id)
            continue
          }
          const held = (ids: readonly string[], path: string) => {
            const { selected, terminals, terminalStorage } = state.current
            if (!terminalStorage) return true
            try {
              if (savedTerminalLayoutUses(terminalStorage, scope, ids, path)) return true
            } catch {
              // Do not remove a workspace when its saved terminals cannot be checked.
              return true
            }
            return (
              ids.some(journal.isStaged) ||
              (!!selected && ids.includes(selected)) ||
              terminals.some(
                (item) =>
                  !item.remote && !item.exited &&
                  !item.deferred &&
                  ((item.owner && ids.includes(item.owner)) ||
                    insideWorkspace(item.cwd, path) ||
                    insideWorkspace(item.shell.workingDirectory, path)),
              )
            )
          }
          if (held([id], worktree?.path ?? project.path)) continue
          let dispatched = false
          try {
            await (entry.retirement === 'sweep' ? cleanupSweptWorkspace : cleanupArchivedWorkspace)(
              owner,
              receipt,
              {
                git: { daemon, storage, rewindScope: scope },
                projectPath,
                committedOnly: entry.committedOnly,
                recovered: (id) => !!entry.recovered || !!pending.get(id)?.recovered,
                beforeRemoval: (ids) => {
                  journal.consume(ids)
                  dispatched = true
                },
                current,
                held,
                checkpoint: state.current.checkpoint,
              },
            )
          } catch (cause) {
            if (stopped || state.current.client !== owner || (!dispatched && !current())) continue
            if (!dispatched && owner.connected) forget(id)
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
    recover.current = () => {
      if (!awaitingCatalog || !state.current.catalog) return
      try {
        awaitingCatalog = journal.recover(state.current.catalog)
        wake.current()
      } catch {
        state.current.report('Could not read the archive cleanup journal.')
      }
    }
    wake.current()
    return () => {
      stopped = true
      if (timer !== undefined) clearTimeout(timer)
      journalRef.current = null
      recover.current = () => {}
      pending.clear()
    }
  }, [client, scope, daemon, catalogReady])
  useEffect(() => {
    recover.current()
  }, [catalog])
  useEffect(() => {
    wake.current()
  }, [selected, terminals, terminalStorage])
  return {
    recordSweep(task: AgentSession) {
      const journal = journalRef.current
      const snapshot = state.current.catalog
      if (!journal || !snapshot) return
      try {
        const projectPath = snapshot.projects.find(
          (project) => project.id === task.project_id,
        )?.path
        if (projectPath)
          journal.stage(
            { receipt: task, projectPath, retirement: 'sweep' },
            snapshot.projectlessRoot,
          )
      } catch {
        state.current.report('Could not save pending workspace cleanup.')
      }
    },
    record(task: AgentSession, undo: boolean, committedOnly: boolean) {
      const journal = journalRef.current
      const snapshot = state.current.catalog
      if (!journal || !snapshot) return
      try {
        if (undo) journal.forget(task.id)
        else {
          const projectPath = snapshot.projects.find(
            (project) => project.id === task.project_id,
          )?.path
          if (projectPath)
            journal.stage({ receipt: task, projectPath, committedOnly }, snapshot.projectlessRoot)
        }
      } catch {
        state.current.report('Could not save pending workspace cleanup.')
      }
    },
    finishBatch() {
      journalRef.current?.finishBatch()
      wake.current()
    },
  }
}
