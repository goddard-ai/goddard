import { isProjectlessPath } from './projectless'
import { seedGithubFixDraft, seedGithubTaskDraft } from './github-task-draft'
import { composerDraftTarget } from './composer-drafts'
import { appendDeepLinkPrompt } from './desktop-deep-link'
import { remoteDraftStore } from './remote-composer'
import { createRemoteArchives } from './remote-archive'
import { createUnseenReplies } from './unseen-replies'
import type { AgentSession } from '@waku/client'
import { restoreDormantWorkspace } from './restore-dormant-workspace'
import { undoTaskArchive } from './task-archive'
import { applyTaskPin } from './task-pin'
import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { createRemoteForks } from './remote-forks'
import { createRemoteFollowUps } from './remote-follow-ups'
import { createRemoteTaskSelection, type DraftWorktree } from './remote-task-selection'
import { sidebarTaskVisible } from './sidebar-tasks'
import type { RemoteHistoryLocation } from './desktop-navigation-history'
import { createDaemonRouting } from './daemon-routing'
import type { createRemoteDaemons } from './remote-daemons'

export type RemoteTaskTarget = {
  hostId: string
  identity: object
  projectId: string
  sessionId: string
  archive?: { at: number; revision: number }
  inspection?: { at: number; revision: number }
}

/** Maintain owner-scoped routing from the catalogs the shell has actually observed. */
export function createDesktopWorkspaceCatalogs(
  remotes: ReturnType<typeof createRemoteDaemons>,
  localClient: () => WakuClient | null,
) {
  const routing = createDaemonRouting({ local: localClient, remote: remotes.clientFor })
  const sidebarClientId = crypto.randomUUID()
  let generation = 0
  const placementRequests = new Set<string>()
  const replies = new WeakMap<object, ReturnType<typeof createUnseenReplies>>()
  const seeded = new WeakMap<object, object>()
  const initialized = new Set<string>()
  const knownHosts = new Set<string>()
  function sync() {
    const hosts = remotes.state.hosts
    for (const id of knownHosts) {
      if (id in hosts) continue
      routing.removeRemote(id)
      knownHosts.delete(id)
    }
    for (const [id, host] of Object.entries(hosts)) {
      knownHosts.add(id)
      if (!host.catalog) {
        // A repointed host has no confirmed catalog, even if its new endpoint
        // happens to contain IDs that belonged to the previous endpoint.
        routing.removeRemote(id)
        continue
      }
      const identity = remotes.identityFor(id)
      if (identity && 'type' in host.catalog && seeded.get(identity) !== host.catalog.sessions) {
        let unseen = replies.get(identity)
        if (!unseen) {
          unseen = createUnseenReplies()
          unseen.setDaemon(JSON.stringify(['remote', id]), initialized.has(id))
          initialized.add(id)
          replies.set(identity, unseen)
        }
        seeded.set(identity, host.catalog.sessions)
        unseen.seed(host.catalog.sessions as readonly AgentSession[])
      }
      routing.replaceRemoteCatalog(
        id,
        host.catalog.projects.map((project) => project.id),
        host.catalog.sessions.map((session) => session.id),
      )
    }
  }
  function currentTask(
    { hostId, identity, projectId, sessionId }: RemoteTaskTarget,
    archived = false,
  ) {
    if (remotes.identityFor(hostId) !== identity) return null
    const host = remotes.state.hosts[hostId]
    const catalog = host?.catalog
    if (!catalog || !('type' in catalog) || catalog.type !== 'taskState') return null
    const task = catalog.sessions.find(
      (item) => item.id === sessionId && item.project_id === projectId,
    )
    if (
      !task ||
      !sidebarTaskVisible(archived ? { ...task, archived_at: null } : task) ||
      catalog.projects.some((p) => p.id === projectId && p.kind === 'friends')
    )
      return null
    const client = host.phase === 'connected' ? remotes.clientFor(hostId) : null
    return { task, client }
  }

  // Inspection can read the exact archived record, but must never authorize
  // a placement change, rename or restore through currentTask.
  function selectedTask(target: RemoteTaskTarget) {
    const receipt = target.inspection
    if (!receipt) return currentTask(target)
    const row = currentTask(target, true)
    return row && !target.archive && row.task.archived_at === receipt.at &&
      (row.task.metadata_revision ?? 0) === receipt.revision ? row : null
  }

  async function connectRemoteTask(target: RemoteTaskTarget) {
    const { hostId, identity, sessionId } = target
    if (remotes.identityFor(hostId) !== identity) throw new Error('The remote host has changed.')
    if (target.inspection ? !selectedTask(target) : !currentTask(target, !!target.archive))
      throw new Error('Could not connect to this remote task.')
    if (remotes.state.hosts[hostId]?.phase !== 'connected' || !remotes.clientFor(hostId))
      await remotes.connect(hostId, true)
    if (target.archive) {
      const row = currentTask(target, true)
      if (
        !row?.client?.connected ||
        row.task.archived_at !== target.archive.at ||
        (row.task.metadata_revision ?? 0) !== target.archive.revision
      )
        throw new Error('The archived task changed. Search again.')
      const client = row.client
      const current = () => currentTask(target, true)?.client === client
      try {
        await undoTaskArchive(
          {
            client,
            daemon: JSON.stringify(['remote', target.hostId, target.projectId]),
            clientId: sidebarClientId,
            generation: () => ++generation,
            current,
          },
          row.task as AgentSession,
        )
      } finally {
        if (current()) await remotes.connect(hostId)
      }
    }
    const result = selectedTask(target)
    if (!result?.client) throw new Error('Could not connect to this remote task.')
    return {
      task: result.task,
      client: routing.clientForSession({ kind: 'remote', hostId }, sessionId),
    }
  }

  const unsubscribe = subscribe(remotes.state, sync, true)
  sync()
  const selection = createRemoteTaskSelection(remotes.state, connectRemoteTask, selectedTask)
  const followUps = createRemoteFollowUps(remotes, selection)
  const archives = createRemoteArchives(remotes, selection, followUps)
  return {
    archives,
    forks: createRemoteForks(remotes, selection, followUps),
    followUps,
    routing,
    hosts: remotes.state.hosts,
    state: remotes.state,
    identityFor: remotes.identityFor,
    clientFor: remotes.clientFor,
    repliesFor: (identity: object) => replies.get(identity),
    applyHostEdit: remotes.applyHostEdit,
    reconnectHost: (id: string) => remotes.connect(id, true),
    // Only a taskState received this run can populate task rows. Keep that
    // snapshot through disconnects, without treating disk metadata as tasks.
    remoteSidebarTasks(scope: 'active' | 'archived' = 'active') {
      return Object.entries(remotes.state.hosts).flatMap(([hostId, host]) => {
        const identity = remotes.identityFor(hostId)
        const catalog = host.catalog
        if (!identity || !catalog || !('type' in catalog) || catalog.type !== 'taskState') return []
        const friends = new Set(
          catalog.projects.filter((p) => p.kind === 'friends').map((p) => p.id),
        )
        const status = host.needsAuth
          ? 'Password required'
          : host.phase === 'connected'
            ? null
            : 'Offline'
        return catalog.sessions
          .filter(
            (task) =>
              !friends.has(task.project_id) &&
              (scope === 'archived'
                ? task.archived_at != null && sidebarTaskVisible({ ...task, archived_at: null })
                : sidebarTaskVisible(task)),
          )
          .map((task) => ({
            target: { hostId, identity, projectId: task.project_id, sessionId: task.id },
            hostName: host.name,
            status,
            task,
          }))
      })
    },
    remoteHistoryTarget({ hostId, identity, id, inspection }: RemoteHistoryLocation): RemoteTaskTarget | null {
      const catalog = remotes.state.hosts[hostId]?.catalog
      if (!catalog || !('type' in catalog) || remotes.identityFor(hostId) !== identity) return null
      const projectId = inspection?.projectId ?? catalog.sessions.find(task => task.id === id)?.project_id
      if (!projectId) return null
      const target: RemoteTaskTarget = { hostId, identity, sessionId: id, projectId }
      if (inspection) target.inspection = { at: inspection.at, revision: inspection.revision }
      return selectedTask(target) ? target : null
    },
    remoteTaskDirectory(target: RemoteTaskTarget) {
      const row = currentTask(target)
      if (!row) return null
      const workspace = row.task.workspace
      if (workspace?.kind === 'worktree') return workspace.path
      return (
        remotes.state.hosts[target.hostId]?.catalog?.projects.find(
          (project) => project.id === target.projectId,
        )?.path ?? null
      )
    },
    async changeRemotePlacement(
      target: RemoteTaskTarget,
      expectedRevision: number,
      action: { kind: 'pin' } | { kind: 'restore'; days: number | null },
    ) {
      const row = currentTask(target)
      if (!row?.client?.connected) throw new Error('The remote task is unavailable.')
      if ((row.task.metadata_revision ?? 0) !== expectedRevision)
        throw new Error('The task changed. Try again.')
      const key = JSON.stringify([target.hostId, target.sessionId])
      if (placementRequests.has(key)) return
      placementRequests.add(key)
      try {
        if (action.kind === 'pin')
          await applyTaskPin(row.client, row.task, sidebarClientId, ++generation)
        else
          await restoreDormantWorkspace(
            {
              client: row.client,
              daemon: JSON.stringify(['remote', target.hostId, target.projectId]),
              clientId: sidebarClientId,
              generation: () => ++generation,
              current: () => currentTask(target)?.client === row.client,
            },
            row.task,
            action.days,
          )
      } finally {
        try {
          if (currentTask(target)?.client === row.client) await remotes.connect(target.hostId)
        } finally {
          placementRequests.delete(key)
        }
      }
      if (action.kind === 'pin') {
        const saved = currentTask(target)
        if (
          saved?.client !== row.client ||
          (saved.task.pinned_at == null) === (row.task.pinned_at == null)
        )
          throw new Error('Could not confirm the remote task pin.')
        return saved.task.pinned_at == null ? ('unpinned' as const) : ('pinned' as const)
      }
    },
    async renameRemoteTask(target: RemoteTaskTarget, title: string) {
      const row = currentTask(target)
      if (!row?.client?.connected || row.task.boss_managed)
        throw new Error('The remote task is unavailable.')
      const response = await row.client.request({
        type: 'updateTaskMetadata',
        updates: [{ session_id: target.sessionId, edit: { type: 'rename', title } }],
      })
      if (currentTask(target)?.client !== row.client)
        throw new Error('The remote connection changed.')
      if (
        response.type !== 'taskStateSaved' ||
        !response.sessions.some(
          (item) => item.id === target.sessionId && item.project_id === target.projectId,
        )
      )
        throw new Error('The daemon did not save the task title.')
      await remotes.connect(target.hostId)
    },
    connectRemoteTask,
    selection,
    selectedRemoteProject() {
      const selected = selection.selectedProject()
      if (!selected) return null
      const { hostId, projectId } = selected
      const identity = remotes.identityFor(hostId)
      const catalog = remotes.state.hosts[hostId]?.catalog
      if (!identity || !catalog) return null
      if (catalog.projectlessRoot) {
        const project = catalog.projects.find((row) => row.id === projectId)
        if (!project || isProjectlessPath(project.path, catalog.projectlessRoot)) return null
      }
      return { hostId, identity, projectId }
    },
    startRemoteDraft(hostId: string, identity: object, projectId: string, options?: {
      source?: { sessionId: string; path: string }
      checkout?: DraftWorktree
      incognito?: boolean
      privateId?: string
      linkedPrompt?: string
      github?: { prompt: string; fixBranch?: string | null }
    }) {
      const source = options?.source
      const project = remotes.state.hosts[hostId]?.catalog?.projects.find(
        (row) => row.id === projectId,
      )
      if (!project || project.kind === 'friends' || !remotes.clientFor(hostId)) return false
      const path = project.path
      const worktreeFor = () => {
        if (!source) return
        const row = currentTask({ hostId, identity, projectId, sessionId: source.sessionId })
        const checkout = row?.task.workspace
        if (checkout?.kind === 'worktree' && checkout.path === source.path && !checkout.adoptedBy)
          return checkout
      }
      if (options?.checkout && (source || options.linkedPrompt)) return false
      const github = options?.github
      if (github && (source || options.checkout || options.linkedPrompt || options.incognito ||
          remotes.identityFor(hostId) !== identity)) return false
      const worktree = github?.fixBranch
        ? { kind: 'newWorktree' as const, baseBranch: github.fixBranch }
        : options?.checkout ?? worktreeFor()
      if (source && !worktree) return false
      const prompt = options?.linkedPrompt
      if (prompt && (source || options.incognito || remotes.identityFor(hostId) !== identity))
        return false
      const drafts = prompt || github ? remoteDraftStore(identity) : null
      if (drafts && drafts.status !== 'ready' && drafts.status !== 'disabled') return false
      const opened = selection.beginDraft(
        hostId,
        projectId,
        () =>
          remotes.identityFor(hostId) === identity && (!source || !!worktreeFor()) &&
          !!remotes.state.hosts[hostId]?.catalog?.projects.some(
            (row) => row.id === projectId && row.path === path && row.kind !== 'friends',
          ),
        worktree,
        options?.incognito,
        options?.privateId,
      )
      if (opened && drafts && github) {
        const seed = github.fixBranch === undefined ? seedGithubTaskDraft : seedGithubFixDraft
        seed(drafts, { id: projectId, project_id: projectId }, github.prompt)
      }
      if (opened && drafts && prompt) {
        const target = composerDraftTarget({ id: projectId }, projectId)
        const existing = drafts.drafts[target.id]?.draft.text ?? ''
        drafts.edit(target, appendDeepLinkPrompt(existing, prompt))
        void drafts.save(target).catch(() => {})
      }
      return opened
    },
    async connectRemoteProject(hostId: string, projectId: string, path: string) {
      const identity = remotes.identityFor(hostId)
      if (!identity) throw new Error('The remote host is unavailable.')
      if (remotes.state.hosts[hostId]?.phase !== 'connected' || !remotes.clientFor(hostId))
        await remotes.connect(hostId, true)
      const host = remotes.state.hosts[hostId]
      if (
        remotes.identityFor(hostId) !== identity ||
        host?.phase !== 'connected' ||
        !host.catalog?.projects.some((project) => project.id === projectId && project.path === path)
      )
        throw new Error('Could not connect to this remote project.')
      return {
        identity,
        client: routing.clientForProject({ kind: 'remote', hostId }, projectId),
      }
    },
    dispose() {
      archives.dispose()
      followUps.dispose()
      selection.dispose()
      unsubscribe()
    },
  }
}
