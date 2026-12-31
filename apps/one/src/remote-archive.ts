import type { RosterArchive } from './roster-archive'
import type { AgentSession } from '@waku/client'
import type { ArchiveRow } from './archive-batch'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import type { createRemoteDaemons } from './remote-daemons'
import type { createRemoteTaskSelection } from './remote-task-selection'
import type { createRemoteFollowUps } from './remote-follow-ups'
import { subscribe } from 'onyxia/valtio'
import { remoteSavedTerminalUses, remoteTerminalUses } from './remote-terminals'
import { cleanupArchivedWorkspace, cleanupSweptWorkspace } from './archive-cleanup'
import { createArchiveCleanupJournal } from './archive-cleanup-journal'
import { archiveTask, sweepTask, undoTaskArchive, type ArchiveContext } from './task-archive'

type RemoteOperation = (
  task: AgentSession,
  undo: boolean,
  confirm: ArchiveContext['confirm'],
  active: () => boolean,
  report: (message: string) => void,
  inspecting?: ArchiveContext['inspecting'],
  roster?: RosterArchive,
) => Promise<AgentSession | null>

export type RemoteArchive = RemoteOperation & {
  identity: object
  hostId: string
  sessions(): readonly ArchiveRow[] | undefined
}

export function createRemoteArchives(
  remotes: ReturnType<typeof createRemoteDaemons>,
  selection: ReturnType<typeof createRemoteTaskSelection>,
  followUps: ReturnType<typeof createRemoteFollowUps>,
) {
  const clientId = crypto.randomUUID()
  let generation = 0
  let disposed = false
  const pending = new Map<object, ReturnType<typeof createArchiveCleanupJournal>>()
  const journals = new WeakMap<object, Promise<ReturnType<typeof createArchiveCleanupJournal>>>()
  const awaitingCatalog = new WeakSet<object>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let running = false
  function schedule() {
    if (!disposed && !timer && !running && pending.size) timer = setTimeout(drain, 30000)
  }
  function journalFor(hostId: string, identity: object) {
    const existing = journals.get(identity)
    if (existing) return existing
    const operation = (async () => {
      const scope = await remotes.terminalScopeFor(hostId, identity)
      const host = remotes.state.hosts[hostId]
      if (
        !scope ||
        disposed ||
        remotes.identityFor(hostId) !== identity ||
        host?.phase !== 'connected' ||
        !host.catalog ||
        !('type' in host.catalog)
      )
        throw new Error('The remote connection changed.')
      let storage: Storage | null = null
      try {
        storage = globalThis.localStorage ?? null
      } catch {}
      const journal = createArchiveCleanupJournal(storage, scope)
      if (journal.recover(host.catalog as unknown as Parameters<typeof journal.recover>[0]))
        awaitingCatalog.add(identity)
      if (journal.pending.size) {
        pending.set(identity, journal)
        schedule()
      }
      return journal
    })()
    journals.set(identity, operation)
    void operation.catch(() => {
      if (journals.get(identity) === operation) journals.delete(identity)
    })
    return operation
  }
  function recoverConnected() {
    if (disposed) return
    for (const [hostId, host] of Object.entries(remotes.state.hosts)) {
      if (host.phase !== 'connected' || !host.catalog || !('type' in host.catalog)) continue
      const identity = remotes.identityFor(hostId)
      if (identity && !journals.has(identity)) void journalFor(hostId, identity).catch(() => {})
      else if (identity && awaitingCatalog.has(identity)) {
        void journalFor(hostId, identity)
          .then((journal) => {
            const latest = remotes.state.hosts[hostId]
            if (
              disposed ||
              remotes.identityFor(hostId) !== identity ||
              latest?.phase !== 'connected' ||
              !latest.catalog ||
              !('type' in latest.catalog)
            )
              return
            if (
              !journal.recover(latest.catalog as unknown as Parameters<typeof journal.recover>[0])
            )
              awaitingCatalog.delete(identity)
            if (journal.pending.size) {
              pending.set(identity, journal)
              schedule()
            }
          })
          .catch(() => {})
      }
    }
  }
  const unsubscribe = subscribe(remotes.state, recoverConnected, true)
  recoverConnected()
  async function drain() {
    if (timer) clearTimeout(timer)
    timer = undefined
    if (running || disposed) return
    running = true
    try {
      await Promise.all(
        Object.entries(remotes.state.hosts).map(async ([hostId, host]) => {
          if (host.phase !== 'connected' || !host.catalog || !('type' in host.catalog)) return
          const identity = remotes.identityFor(hostId)
          if (identity) await journalFor(hostId, identity).catch(() => {})
        }),
      )
      if (disposed) return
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
                git: {
                  daemon: JSON.stringify(['remote', hostId, task.project_id]),
                  storage: localStorage,
                  rewindScope: JSON.stringify(['remote', transport]),
                  remoteScope: JSON.stringify(['remote', transport]),
                },
                projectPath: entry.projectPath,
                committedOnly: entry.committedOnly,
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
            // Never retry a failed discard against files edited after the warning.
            if (entry.committedOnly && journal.pending.get(id) === entry) journal.forget(id)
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
    const run: RemoteOperation = async (task, undo, confirm, active, report, inspecting, roster) => {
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
      // Recover the host journal before writing a new receipt so a stale
      // catalog cannot erase a retirement that this action just confirmed.
      const journal = await journalFor(hostId, identity)
      if (!current()) throw new Error('The remote connection changed.')
      let committedOnly = false
      const context = {
        daemon: JSON.stringify(['remote', hostId, projectId]),
        client,
        clientId,
        generation: () => ++generation,
        current,
        confirm,
        inspecting,
        queue: () => followUps.watchReady(hostId, identity, sessionId),
        committedOnly: () => {
          committedOnly = true
        },
      }
      const result = undo
        ? await undoTaskArchive(context, task)
        : sweep
          ? await sweepTask(context, task, sweep.days)
          : await archiveTask(context, task, roster)
      if (!result) return null
      if (!current() || result.project_id !== projectId)
        throw new Error('The remote connection changed.')
      if (undo) journal.forget(sessionId)
      else if (!result.boss_managed) {
        journal.stage(
          {
            receipt: result,
            committedOnly,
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
    return Object.assign(run, {
      identity,
      hostId,
      sessions() {
        if (disposed || remotes.identityFor(hostId) !== identity) return
        const host = remotes.state.hosts[hostId]
        if (host?.phase !== 'connected' || !host.catalog || !('type' in host.catalog)) return
        return host.catalog.sessions
      },
    })
  }
  return {
    forTask,
    drain,
    dispose() {
      disposed = true
      unsubscribe()
      if (timer) clearTimeout(timer)
      pending.clear()
    },
  }
}
