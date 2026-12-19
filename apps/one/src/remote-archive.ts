import type { AgentSession } from '@waku/client'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import type { createRemoteDaemons } from './remote-daemons'
import type { createRemoteTaskSelection } from './remote-task-selection'
import type { createRemoteFollowUps } from './remote-follow-ups'
import { remoteSavedTerminalUses, remoteTerminalUses } from './remote-terminals'
import { cleanupArchivedWorkspace, cleanupSweptWorkspace } from './archive-cleanup'
import { createArchiveCleanupJournal } from './archive-cleanup-journal'
import { archiveTask, sweepTask, undoTaskArchive, type ArchiveContext } from './task-archive'

export type RemoteArchive = (
  task: AgentSession,
  undo: boolean,
  confirm: ArchiveContext['confirm'],
  active: () => boolean,
  report: (message: string) => void,
) => Promise<AgentSession | null>

export function createRemoteArchives(
  remotes: ReturnType<typeof createRemoteDaemons>,
  selection: ReturnType<typeof createRemoteTaskSelection>,
  followUps: ReturnType<typeof createRemoteFollowUps>,
) {
  const clientId = crypto.randomUUID()
  let generation = 0
  let disposed = false
  const pending = new Map<object, ReturnType<typeof createArchiveCleanupJournal>>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let running = false
  function schedule() {
    if (!disposed && !timer && !running && pending.size) timer = setTimeout(drain, 30000)
  }
  async function drain() {
    if (timer) clearTimeout(timer)
    timer = undefined
    if (running || disposed) return
    running = true
    try {
      for (const [identity, journal] of pending) {
        const hostId = Object.keys(remotes.state.hosts).find(
          (id) => remotes.identityFor(id) === identity,
        )
        if (!hostId) {
          pending.delete(identity)
          continue
        }
        const client = remotes.clientFor(hostId)
        if (!client?.connected) continue
        const entries = [...journal.pending]
        const host = remotes.state.hosts[hostId]
        if (host?.phase !== 'connected') continue
        const snapshot = host.catalog
        if (!snapshot || !('type' in snapshot)) continue
        const revisions = new Map(
          snapshot.sessions.map((task) => [task.id, task.metadata_revision ?? 0]),
        )
        // A successful sidebar intent can race a refresh started before that edit.
        // Retry only the read, never the archive or removal.
        if (
          entries.some(
            ([id, entry]) => (revisions.get(id) ?? -1) < (entry.receipt.metadata_revision ?? 0),
          )
        ) {
          await remotes.connect(hostId)
        }
        for (const [id, entry] of entries) {
          const current = () =>
            !disposed &&
            remotes.identityFor(hostId) === identity &&
            remotes.clientFor(hostId) === client &&
            remotes.state.hosts[hostId]?.phase === 'connected' &&
            journal.pending.get(id) === entry
          if (!current()) continue
          const catalog = remotes.state.hosts[hostId]?.catalog
          if (!catalog || !('type' in catalog)) continue
          const task = catalog.sessions.find((row) => row.id === id)
          if (task && (task.metadata_revision ?? 0) < (entry.receipt.metadata_revision ?? 0))
            continue
          if (
            !task ||
            task.archived_at !== entry.receipt.archived_at ||
            (entry.retirement === 'sweep' && task.dormant_at !== entry.receipt.dormant_at) ||
            task.metadata_revision !== entry.receipt.metadata_revision
          ) {
            journal.forget(id)
            continue
          }
          const transport = await remotes.terminalScopeFor(hostId, identity).catch(() => null)
          if (!transport || !current()) continue
          const held = (ids: readonly string[], path: string) =>
            (selection.state.hostId === hostId &&
              !!selection.state.sessionId &&
              ids.includes(selection.state.sessionId)) ||
            remoteTerminalUses(identity, ids, path) ||
            remoteSavedTerminalUses(localStorage, transport, ids, path)
          try {
            await (entry.retirement === 'sweep' ? cleanupSweptWorkspace : cleanupArchivedWorkspace)(
              client,
              entry.receipt,
              {
                projectPath: entry.projectPath,
                current,
                held,
                // A remote task may have completed without ever being selected on this desktop.
                recovered: () => true,
                checkpoint: async (taskId) => {
                  await followUps.checkpointsFor(hostId, identity)?.ensure(taskId)
                },
                beforeRemoval: journal.consume,
              },
            )
          } catch {
            // Removal consumes the journal before dispatch. If it is still
            // pending, failure happened earlier and a later retry is safe.
            if (!disposed && remotes.identityFor(hostId) === identity)
              reports.get(identity)?.(
                'Could not confirm remote workspace cleanup. Check the host before retrying.',
              )
          }
        }
        if (!journal.pending.size) pending.delete(identity)
      }
    } finally {
      running = false
      schedule()
    }
  }
  const reports = new WeakMap<object, (message: string) => void>()
  function forTask(
    { hostId, identity, projectId, sessionId }: RemoteTaskTarget,
    sweep?: { days: number | null },
  ): RemoteArchive {
    return async (task, undo, confirm, active, report) => {
      const client = remotes.clientFor(hostId)
      const current = () =>
        !disposed &&
        active() &&
        remotes.identityFor(hostId) === identity &&
        remotes.clientFor(hostId) === client
      const catalog = remotes.state.hosts[hostId]?.catalog
      const project = catalog?.projects.find((row) => row.id === projectId)
      if (
        !client?.connected ||
        !current() ||
        !catalog ||
        !('type' in catalog) ||
        !project ||
        project.kind === 'friends' ||
        task.id !== sessionId ||
        task.project_id !== projectId
      )
        throw new Error('The remote task is unavailable.')
      const context = { client, clientId, generation: () => ++generation, current, confirm }
      const result = undo
        ? await undoTaskArchive(context, task)
        : sweep
          ? await sweepTask(context, task, sweep.days)
          : await archiveTask(context, task)
      if (!result) return null
      if (!current() || result.project_id !== projectId)
        throw new Error('The remote connection changed.')
      const journal = pending.get(identity) ?? createArchiveCleanupJournal(null, 'remote')
      if (undo) journal.forget(sessionId)
      else {
        journal.stage(
          {
            receipt: result,
            projectPath: project.path,
            ...(sweep ? { retirement: 'sweep' as const } : {}),
          },
          catalog.projectlessRoot,
        )
        journal.finishBatch()
        if (journal.pending.size) {
          pending.set(identity, journal)
          reports.set(identity, report)
        }
      }
      try {
        await remotes.connect(hostId)
      } finally {
        schedule()
      }
      if (!current()) throw new Error('The remote connection changed.')
      return result
    }
  }
  return {
    forTask,
    drain,
    dispose() {
      disposed = true
      if (timer) clearTimeout(timer)
      pending.clear()
    },
  }
}
