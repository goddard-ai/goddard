import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { ProjectName } from './project-display-names'
import { invalidateCheckout } from './workspace-invalidation'
import type { DesktopLocale } from './desktop-language'
import type { BranchUpstreamSnapshot, Project, RepoBranch, WakuClient } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { isProjectlessPath } from './projectless'
import { beginGitOperation, gitPanelFor, watchGitCheckout, watchGitOperation, pendingGitOperation } from './git-operation'
import { claimRemoteGitOwner, remoteGitOwnerMatches } from './remote-git-owner'
import { pushReviewedBranch } from './git-push'
import {
  checkPickerConflict,
  pickerConflictTarget,
  replaceSyncRecord,
  resolveSyncInChat,
  runGitSync,
  syncDetails,
  syncResolutionPrompt,
  unconfirmedPickerTarget,
} from './git-sync'

export type SyncScope = {
  daemon: string
  client: WakuClient
  cwd: string
  current: () => boolean
  remoteOwner?: string | null
  verifyRoot?: () => Promise<boolean>
}
export type SyncProject = SyncScope & {
  remote?: { hostId: string; identity: object; projectId: string }
  resolveOwner?: () => Promise<string | null>
  projectId: string
  temporary?: boolean
  selected?: boolean
  recent?: number
  createdAt?: number
  id: string
  name: string
  host?: string
  status?: BranchUpstreamSnapshot
}
export type SyncTarget = { branch: string; upstream: string; cwd: string; current: boolean; recovery?: string; review?: string }

export function syncProjects(
  projects: readonly Project[],
  daemon: string,
  client: WakuClient | null,
  currentLocal: (id: string, path: string) => boolean,
  projectName: ProjectName,
  catalogs?: WorkspaceCatalogs,
  transportFor?: (host: string, identity: object) => Promise<string | null | undefined>,
) {
  const result: SyncProject[] = []
  if (client?.connected)
    for (const { id, path, name, created_at, temporary } of projects) {
      result.push({
        daemon,
        client,
        cwd: path,
        projectId: id,
        id: JSON.stringify([daemon, id]),
        name: projectName(id) ?? name,
        createdAt: created_at,
        temporary,
        current: () => client.connected && currentLocal(id, path),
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
      const { id, path } = project
      const daemon = JSON.stringify(['remote', hostId, id])
      result.push({
        daemon,
        client: remote,
        remoteOwner: null,
        remote: { hostId, identity, projectId: id },
        resolveOwner: async () => {
          const transport = await transportFor?.(hostId, identity)
          return transport ? JSON.stringify(['remote', transport]) : null
        },
        cwd: path,
        projectId: JSON.stringify([hostId, id]),
        id: daemon,
        name: projectName(id, hostId) ?? project.name,
        temporary: 'temporary' in project && project.temporary,
        createdAt: 'created_at' in project ? project.created_at : undefined,
        host: host.name,
        current: () =>
          remote.connected &&
          catalogs?.clientFor(hostId) === remote &&
          catalogs.identityFor(hostId) === identity &&
          !!catalogs.hosts[hostId]?.catalog?.projects.some(
            (p) => p.id === id && p.path === path,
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

export function syncProjectOrder(projects: SyncProject[], query = '') {
  function rank(project: SyncProject) {
    const upstream = project.status?.upstream
    return upstream?.ahead ? 0 : upstream?.behind ? 1 : 2
  }
  const needle = query.trim()
  const scores = new Map<SyncProject, number>()
  for (const project of projects) {
    const score = needle
      ? fuzzyScore(needle, [project.name, project.cwd, project.host, 'project sync branch'].join(' '))
      : 0
    if (score != null) scores.set(project, score)
  }
  return [...scores.keys()].sort(
    (a, b) =>
      scores.get(b)! - scores.get(a)! ||
      rank(a) - rank(b) ||
      Number(!!b.selected) - Number(!!a.selected) ||
      (b.recent ?? 0) - (a.recent ?? 0),
  )
}

export function syncChoiceIndex(rows: readonly { id: string; project?: SyncProject }[], cursor: string | null) {
  const previous = rows.findIndex((row) => row.id === cursor)
  if (previous >= 0) return previous
  return Math.max(0, rows.findIndex((row) => row.project?.selected))
}

export async function probeProject(project: SyncProject) {
  if (!project.current()) return
  const reply = await project.client.request({
    type: 'workspace',
    operation: { type: 'inspectUpstreamStatus', cwd: project.cwd },
  })
  if (!project.current() || reply.type !== 'workspace' || reply.result.type !== 'upstreamStatus')
    return
  return reply.result.snapshot ?? undefined
}

export async function loadSyncTargets(scope: SyncScope, session: boolean) {
  if (!scope.current()) throw new Error('The selected checkout changed.')
  if (scope.verifyRoot && (!(await scope.verifyRoot()) || !scope.current()))
    throw new Error('The terminal checkout changed. Reopen the sync picker.')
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

export type PickerConflict = {
  scope: SyncScope
  checkout: string
  target: SyncTarget
  record: string
  conflict: { in_progress: 'rebase' | 'merge'; files: string[] }
  canMerge: boolean
}

function ownsCheckout(scope: SyncScope, checkout: string, storage: Storage) {
  return scope.remoteOwner === undefined ||
    (!!scope.remoteOwner && remoteGitOwnerMatches(storage, checkout, scope.remoteOwner))
}

export function pickerConflict(scope: SyncScope, cwd: string, storage: Storage): PickerConflict | null {
  const checkout = JSON.stringify([scope.daemon, cwd])
  const record = storage.getItem('goddard.one.pending-sync:' + checkout)
  if (!record || !ownsCheckout(scope, checkout, storage) || !scope.current() || !scope.client.connected) return null
  const target = pickerConflictTarget(record)
  const details = syncDetails(record)
  if (!target || !details?.conflict) return null
  return {
    scope, checkout, record, conflict: details.conflict, canMerge: details.canMerge,
    target: { ...target, cwd, current: scope.cwd === cwd },
  }
}

// Project selection may await both a transport identity and an upstream probe.
// Dismissal cancels those reads' authority to dispatch, never an accepted sync.
export async function prepareSyncProject(
  project: SyncProject,
  keepOpen: boolean,
  storage: Storage,
  open: () => boolean,
) {
  const checkout = JSON.stringify([project.daemon, project.cwd])
  let interrupted = !!pendingGitOperation(checkout)
  const stop = watchGitOperation(checkout, () => { interrupted = true })
  const visit = watchGitCheckout(project.client, () => !interrupted && project.current())
  function current() {
    if (!open()) return false
    if (!visit.current()) throw new Error('The selected checkout changed.')
    return true
  }
  try {
    if (!current()) return
    let owner: SyncScope = project
    if (project.resolveOwner) {
      const remoteOwner = await project.resolveOwner()
      if (!current()) return
      if (!remoteOwner) throw new Error('The remote checkout changed.')
      owner = { ...project, remoteOwner }
    }
    let target: SyncTarget | undefined
    if (keepOpen && !pickerConflict(owner, owner.cwd, storage)) {
      const status = project.status ?? (await probeProject(project))
      if (!current()) return
      if (!status?.current || !status.upstream) throw new Error('This branch has no upstream.')
      target = {
        cwd: owner.cwd,
        branch: status.current,
        upstream: status.upstream.name,
        current: false,
      }
    }
    return { owner, target }
  } finally {
    visit.stop()
    stop()
  }
}

// Detached worktrees disappear from listRepoBranches. Offer only the stopped
// attempts launched from this picker, and never turn a stale row into a pull.
export function includeStoppedTargets(scope: SyncScope, entries: SyncTarget[], storage: Storage) {
  const stopped: SyncTarget[] = []
  const prefix = 'goddard.one.pending-sync:'
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i)
    if (!key?.startsWith(prefix)) continue
    let pair: unknown
    try {
      pair = JSON.parse(key.slice(prefix.length))
    } catch {
      continue
    }
    if (!Array.isArray(pair) || pair[0] !== scope.daemon || typeof pair[1] !== 'string') continue
    const cwd = pair[1]
    const raw = storage.getItem(key)
    const review = raw && unconfirmedPickerTarget(raw)
    if (raw && review && (cwd === scope.cwd || review.picker === scope.cwd) &&
        scope.client.connected && scope.current() && ownsCheckout(scope, key.slice(prefix.length), storage)) {
      stopped.push({
        branch: review.branch, upstream: review.upstream, cwd, current: scope.cwd === cwd, review: raw,
      })
      continue
    }
    const pending = pickerConflict(scope, cwd, storage)
    if (pending && (cwd === scope.cwd || syncDetails(pending.record)?.picker === scope.cwd))
      stopped.push({ ...pending.target, recovery: pending.record })
  }
  return [...stopped, ...entries.filter((entry) => !stopped.some((row) => row.cwd === entry.cwd))]
}

export const syncReviewLabels = {
  en: { review: 'Review sync', confirm: 'I checked the sync', dismissed: 'Sync notice dismissed.' },
  ja: {
    review: '同期を確認',
    confirm: '同期を確認しました',
    dismissed: '同期の通知を閉じました。',
  },
  'zh-CN': { review: '检查同步', confirm: '我已检查同步', dismissed: '已关闭同步提醒。' },
}

export type BaseSyncReview = { record: string; cwd: string; head: string; origin: string | null }

export async function acknowledgePanelSync(
  scope: SyncScope,
  record: string,
  storage: Storage,
  confirmed?: BaseSyncReview,
): Promise<BaseSyncReview | null> {
  const { cwd, daemon } = scope
  const checkout = JSON.stringify([daemon, cwd])
  if (scope.verifyRoot && !(await scope.verifyRoot())) throw new Error('The terminal checkout changed.')
  if (!scope.current() || !scope.client.connected || pendingGitOperation(checkout) ||
      !ownsCheckout(scope, checkout, storage)) throw new Error('The selected checkout changed.')
  const pending = unconfirmedPickerTarget(record)
  if (!pending) {
    if (confirmed) throw new Error('The pending sync changed. Check the checkout.')
    replaceSyncRecord(storage, 'goddard.one.pending-sync:' + checkout, record, null)
    return null
  }
  const review = await reviewBaseSync(scope, {
    branch: pending.branch, upstream: pending.upstream, cwd, current: true, review: record,
  }, storage, confirmed)
  return confirmed ? null : review
}

// A lost reply is not proof of a conflict. Inspect twice, once to show the
// user what landed and again before dismissing exactly that attempt.
export async function reviewBaseSync(
  scope: SyncScope,
  target: SyncTarget,
  storage: Storage,
  confirmed?: BaseSyncReview,
): Promise<BaseSyncReview> {
  const { client } = scope
  const { review: record, cwd } = target
  const pending = record && unconfirmedPickerTarget(record)
  const checkout = JSON.stringify([scope.daemon, cwd])
  const key = 'goddard.one.pending-sync:' + checkout
  const changed = 'The base checkout or pending sync changed. Review it again.'
  if (!record || !pending || (pending.picker !== scope.cwd && cwd !== scope.cwd) ||
      pending.branch !== target.branch || pending.upstream !== target.upstream ||
      (confirmed && (record !== confirmed.record || cwd !== confirmed.cwd))) throw new Error(changed)
  const current = () => client.connected && scope.current() && ownsCheckout(scope, checkout, storage) &&
    storage.getItem(key) === record &&
    storage.getItem('goddard.one.pending-commit:' + checkout) === null &&
    storage.getItem('goddard.one.legacy-landing:' + checkout) === null
  if (!current()) throw new Error(changed)
  const finish = beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation is still running.')
  const visit = watchGitCheckout(client, current)
  const panel = gitPanelFor(checkout)
  try {
    if (scope.verifyRoot && (!(await scope.verifyRoot()) || !visit.current())) throw new Error(changed)
    panel?.changing(true)
    const reply = await client.request({
      type: 'workspace', operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    const snapshot = reply.type === 'workspace' && reply.result.type === 'gitPanel'
      ? reply.result.snapshot : null
    if (!visit.current()) throw new Error(changed)
    if (!snapshot?.head || snapshot.branch !== pending.branch ||
        snapshot.upstream?.name !== pending.upstream || snapshot.staged.length || snapshot.unstaged.length)
      throw new Error('Check the branch and resolve any pending changes in ' + cwd + ' first.')
    const { head, origin_url: origin } = snapshot
    if (confirmed) {
      if (confirmed.head !== head || confirmed.origin !== origin) throw new Error(changed)
      if (scope.verifyRoot && (!(await scope.verifyRoot()) || !visit.current())) throw new Error(changed)
      replaceSyncRecord(storage, key, record, null)
    }
    return { record, cwd, head, origin }
  } finally {
    visit.stop()
    finish()
    panel?.changing(false)
  }
}

export async function syncCheckout(
  scope: SyncScope,
  target: SyncTarget,
  merge: boolean,
  storage: Storage,
  recovery?: { kind: 'abort' | 'merge'; record: string },
) {
  const { client, daemon } = scope
  if (target.review) throw new Error('Review the pending sync before continuing.')
  const { cwd, branch, upstream } = target
  const checkout = JSON.stringify([daemon, cwd])
  const key = 'goddard.one.pending-sync:' + checkout
  if (scope.remoteOwner !== undefined && (!scope.current() || !client.connected ||
      !scope.remoteOwner || claimRemoteGitOwner(storage, checkout, scope.remoteOwner) !== 'ready'))
    throw new Error('Check the remote checkout owner before syncing.')
  const current = () =>
    ownsCheckout(scope, checkout, storage) &&
    scope.current() &&
    client.connected &&
    storage.getItem('goddard.one.pending-commit:' + checkout) === null &&
    storage.getItem('goddard.one.legacy-landing:' + checkout) === null
  const panel = gitPanelFor(checkout)
  const stopped = recovery && pickerConflictTarget(recovery.record)
  if (recovery && (!stopped || stopped.branch !== branch || stopped.upstream !== upstream))
    throw new Error('The selected sync conflict changed.')
  if (!current() || storage.getItem(key) !== (recovery?.record ?? null) ||
      (!recovery && panel && !panel.available()))
    throw new Error('Check the connection and any pending Git operation before syncing.')
  const finish = beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation is still running')
  const visit = watchGitCheckout(client, current)
  try {
    panel?.changing(true)
    if (scope.verifyRoot && (!(await scope.verifyRoot()) || !visit.current()))
      throw new Error('The terminal checkout changed. Reopen the sync picker.')
    if (recovery?.kind === 'abort')
      return await runGitSync(client, cwd, null, recovery, storage, key, visit.current, {
        verifyRoot: scope.verifyRoot,
      })
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    const snapshot =
      reply.type === 'workspace' && reply.result.type === 'gitPanel' ? reply.result.snapshot : null
    if (
      !snapshot ||
      (!recovery && (snapshot.branch !== branch || snapshot.upstream?.name !== upstream)) ||
      !visit.current()
    )
      throw new Error('The branch or upstream changed. Review the checkout before syncing.')
    const result = await runGitSync(
      client,
      cwd,
      null,
      recovery ?? { kind: 'sync', reviewed: snapshot, strategy: merge ? 'merge' : 'rebase', picker: scope.cwd },
      storage,
      key,
      visit.current,
      { verifyRoot: scope.verifyRoot },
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
      if (scope.verifyRoot && (!(await scope.verifyRoot()) || !canPublish())) throw new Error(changed)
      await pushReviewedBranch(
        client, cwd, null, { reviewed: pulled, historyHead: undefined }, canPublish, 'sync', scope.verifyRoot,
      )
    }
    return result
  } finally {
    visit.stop()
    finish()
    panel?.changing(false)
    invalidateCheckout(client, cwd)
  }
}

export type SyncResolution = PickerConflict | {
  scope: SyncScope
  checkout: string
  target: { cwd: string }
  record: string
  baseTaskId: string
  destination: string
  acceptBase: (base: string) => void
}

export async function preparePickerResolution(
  recovery: SyncResolution,
  storage: Storage,
  open: (prompt: string, current: () => boolean, recheck: () => Promise<void>) => Promise<void>,
  locale: DesktopLocale = 'en',
) {
  const { scope, checkout, target, record } = recovery
  const key = 'goddard.one.pending-sync:' + checkout
  const current = () => scope.client.connected && scope.current() &&
    ownsCheckout(scope, checkout, storage) &&
    storage.getItem('goddard.one.pending-commit:' + checkout) === null &&
    storage.getItem('goddard.one.legacy-landing:' + checkout) === null
  const prompt = syncResolutionPrompt(record, locale)
  const details = syncDetails(record)
  const matches = 'baseTaskId' in recovery
    ? details?.baseTaskId === recovery.baseTaskId && details.destination === recovery.destination &&
      !details.resolvingBase && scope.cwd === target.cwd
    : !!pickerConflictTarget(record)
  if (checkout !== JSON.stringify([scope.daemon, target.cwd]) ||
      !current() || storage.getItem(key) !== record || !prompt || !matches)
    throw new Error('The selected sync conflict changed.')
  const finish = beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation is still running.')
  const visit = watchGitCheckout(scope.client, current)
  const panel = gitPanelFor(checkout)
  try {
    if (scope.verifyRoot && (!(await scope.verifyRoot()) || !visit.current()))
      throw new Error('The terminal checkout changed. Review the conflict again.')
    panel?.changing(true)
    if ('baseTaskId' in recovery) {
      await resolveSyncInChat(scope.client, target.cwd, storage, key, record, (destination) => {
        if (destination) recovery.acceptBase(destination)
        return visit.current()
      }, async (text, destination, active, recheck) => {
        await open(text, active, recheck)
        // A rebase onto the current base has no metadata save to settle the journal.
        if (!destination) replaceSyncRecord(storage, key, record, null)
      }, locale)
      return
    }
    const active = () => visit.current() && storage.getItem(key) === record
    async function recheck() {
      if (!active()) throw new Error('The selected sync conflict changed.')
      await checkPickerConflict(scope.client, target.cwd, record)
      if (scope.verifyRoot && (!active() || !(await scope.verifyRoot())))
        throw new Error('The terminal checkout changed. Review the conflict again.')
      if (!active()) throw new Error('The selected sync conflict changed.')
    }
    await recheck()
    await open(prompt, active, recheck)
    // Opening the new chat intentionally ends the original selection.
    replaceSyncRecord(storage, key, record, null)
  } finally {
    visit.stop()
    finish()
    panel?.changing(false)
  }
}
