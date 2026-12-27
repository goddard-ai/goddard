import type { BranchUpstreamSnapshot, Project, RepoBranch, WakuClient } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { isProjectlessPath } from './projectless'
import { beginGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { pushReviewedBranch } from './git-push'
import { runGitSync } from './git-sync'

export type SyncScope = { daemon: string; client: WakuClient; cwd: string; current: () => boolean }
export type SyncProject = SyncScope & {
  projectId: string
  selected?: boolean
  recent?: number
  id: string
  name: string
  host?: string
  status?: BranchUpstreamSnapshot
}
export type SyncTarget = { branch: string; upstream: string; cwd: string; current: boolean }

export function syncProjects(
  projects: readonly Project[],
  daemon: string,
  client: WakuClient | null,
  currentClient: () => WakuClient | null,
  catalogs?: WorkspaceCatalogs,
) {
  const result: SyncProject[] = []
  if (client?.connected)
    for (const project of projects) {
      result.push({
        daemon,
        client,
        cwd: project.path,
        projectId: project.id,
        id: JSON.stringify([daemon, project.id]),
        name: project.name,
        current: () => currentClient() === client,
      })
    }
  for (const [hostId, host] of Object.entries(catalogs?.hosts ?? {})) {
    const remote = catalogs?.clientFor(hostId)
    const identity = catalogs?.identityFor(hostId)
    if (!remote?.connected || !identity || !host.catalog) continue
    for (const project of host.catalog.projects) {
      if (
        project.kind === 'friends' ||
        isProjectlessPath(project.path, host.catalog.projectlessRoot)
      )
        continue
      const daemon = JSON.stringify(['remote', hostId, project.id])
      result.push({
        daemon,
        client: remote,
        cwd: project.path,
        projectId: JSON.stringify([hostId, project.id]),
        id: daemon,
        name: project.name,
        host: host.name,
        current: () =>
          catalogs?.clientFor(hostId) === remote &&
          catalogs.identityFor(hostId) === identity &&
          !!catalogs.hosts[hostId]?.catalog?.projects.some(
            (p) => p.id === project.id && p.path === project.path,
          ),
      })
    }
  }
  return result
}

export function syncTargets(entries: RepoBranch[], workspace?: string) {
  const targets: SyncTarget[] = []
  for (const { name, upstream, checkedOutIn: cwd, remote } of entries) {
    if (remote != null || !upstream || !cwd) continue
    const current = workspace === cwd || !!workspace?.startsWith(cwd.replace(/\/$/, '') + '/')
    targets.push({ branch: name, upstream, cwd, current })
  }
  return targets.sort((a, b) => Number(b.current) - Number(a.current))
}

export function syncProjectOrder(projects: SyncProject[]) {
  function rank(project: SyncProject) {
    const upstream = project.status?.upstream
    return upstream?.ahead ? 0 : upstream?.behind ? 1 : 2
  }
  return [...projects].sort(
    (a, b) =>
      rank(a) - rank(b) ||
      Number(!!b.selected) - Number(!!a.selected) ||
      (b.recent ?? 0) - (a.recent ?? 0),
  )
}

export async function probeProject(project: SyncProject) {
  const reply = await project.client.request({
    type: 'workspace',
    operation: { type: 'inspectUpstreamStatus', cwd: project.cwd },
  })
  if (!project.current() || reply.type !== 'workspace' || reply.result.type !== 'upstreamStatus')
    return
  return reply.result.snapshot ?? undefined
}

export async function loadSyncTargets(scope: SyncScope, session: boolean) {
  const reply = await scope.client.request({
    type: 'workspace',
    operation: { type: 'listRepoBranches', cwd: scope.cwd },
  })
  if (!scope.current() || reply.type !== 'workspace' || reply.result.type !== 'repoBranches')
    throw new Error('Could not load branches.')
  return reply.result.entries
    ? syncTargets(reply.result.entries, session ? scope.cwd : undefined)
    : null
}

export async function syncCheckout(
  scope: SyncScope,
  target: SyncTarget,
  merge: boolean,
  storage: Storage,
) {
  const { client, daemon } = scope
  const { cwd, branch, upstream } = target
  const checkout = JSON.stringify([daemon, cwd])
  const key = 'goddard.one.pending-sync:' + checkout
  const current = () =>
    scope.current() &&
    client.connected &&
    storage.getItem('goddard.one.pending-commit:' + checkout) === null &&
    storage.getItem('goddard.one.legacy-landing:' + checkout) === null
  const panel = gitPanelFor(checkout)
  if (!current() || storage.getItem(key) !== null || (panel && !panel.available()))
    throw new Error('Check the connection and any pending Git operation before syncing.')
  const finish = beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation is still running')
  const visit = watchGitCheckout(client, current)
  try {
    panel?.changing(true)
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    const snapshot =
      reply.type === 'workspace' && reply.result.type === 'gitPanel' ? reply.result.snapshot : null
    if (
      !snapshot ||
      snapshot.branch !== branch ||
      snapshot.upstream?.name !== upstream ||
      !visit.current()
    )
      throw new Error('The branch or upstream changed. Review the checkout before syncing.')
    const result = await runGitSync(
      client,
      cwd,
      null,
      { kind: 'sync', reviewed: snapshot, strategy: merge ? 'merge' : 'rebase' },
      storage,
      key,
      visit.current,
    )
    if (result === null) return null

    // Only the branch picker syncs in both directions. A pull can rewrite
    // HEAD, so review the resulting branch before publishing its commits.
    const canPublish = () => visit.current() && storage.getItem(key) === null
    const changed = 'Pull completed but the checkout changed. Review the branch before pushing.'
    if (!canPublish()) throw new Error(changed)
    const after = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    const pulled = after.type === 'workspace' && after.result.type === 'gitPanel'
      ? after.result.snapshot : null
    if (!canPublish() || !pulled || pulled.branch !== branch ||
        pulled.origin_url !== snapshot.origin_url || pulled.upstream?.name !== upstream ||
        pulled.upstream.behind !== 0) throw new Error(changed)
    if (pulled.upstream.ahead > 0) {
      if (!pulled.can_push || !pulled.head) throw new Error(changed)
      await pushReviewedBranch(client, cwd, null, pulled, canPublish, 'sync')
    }
    return result
  } finally {
    visit.stop()
    finish()
    panel?.changing(false)
  }
}
