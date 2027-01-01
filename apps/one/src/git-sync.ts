import { desktopText, type DesktopLocale } from './desktop-language'
import { conflictPrompt } from './git-conflict-text'
import type { createComposerDraftStore } from './composer-draft-store'
import { readCommitHead } from './git-commit-journal'
import { checkBaseOwner, saveBase, type BaseTarget } from './git-base'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'

type Target = BaseTarget | { branch: string; upstream: string }
type SyncRecord = {
  attempt: string
  completedHead?: string | null
  stoppedHead?: string
  resolvingBase?: true
  picker?: string
  target: Target
  conflict?: { in_progress: 'merge' | 'rebase'; files: string[] }
}

function decode(raw: string): SyncRecord | null {
  try {
    const row = JSON.parse(raw) as SyncRecord
    if (
      !row.attempt ||
      typeof row.attempt !== 'string' ||
      typeof row.target?.branch !== 'string' ||
      ('destination' in row.target
        ? typeof row.target.destination !== 'string' ||
          typeof row.target.taskId !== 'string' ||
          (row.target.original !== null && typeof row.target.original !== 'string')
        : typeof row.target.upstream !== 'string')
    )
      return null
    if (
      'completedHead' in row &&
      (!('destination' in row.target) ||
        row.conflict ||
        (row.completedHead !== null &&
          (typeof row.completedHead !== 'string' || !row.completedHead)))
    )
      return null
    if ('resolvingBase' in row &&
        (row.resolvingBase !== true || !row.conflict || !('destination' in row.target))) return null
    if ('picker' in row && (typeof row.picker !== 'string' || !row.picker ||
        'destination' in row.target)) return null
    const conflict = row.conflict
    if (
      conflict &&
      ((conflict.in_progress !== 'rebase' && conflict.in_progress !== 'merge') ||
        !Array.isArray(conflict.files) ||
        !conflict.files.every((file) => typeof file === 'string'))
    )
      return null
    return row
  } catch {
    return null
  }
}

// A rejected base push can sync a sibling checkout. The originating task's
// own journal will be clear even while that sync is awaiting review.
export function requireReviewedBaseSync(storage: Storage, origin: string, base: string) {
  const prefix = 'goddard.one.pending-sync:'
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i)
    if (!key?.startsWith(prefix)) continue
    const raw = storage.getItem(key)
    const record = raw && decode(raw)
    if (!record || !record.picker || record.target.branch !== base) continue
    let pair: unknown
    try {
      pair = JSON.parse(key.slice(prefix.length))
    } catch {
      continue
    }
    if (Array.isArray(pair) && JSON.stringify([pair[0], record.picker]) === origin)
      throw new Error('The base sync needs attention. Check the base checkout before pushing.')
  }
}

export function unconfirmedPickerTarget(raw: string) {
  const record = decode(raw)
  if (!record?.picker || record.conflict || 'destination' in record.target) return null
  return { ...record.target, picker: record.picker }
}

export function pickerConflictTarget(raw: string) {
  const record = decode(raw)
  if (!record?.picker || !record.conflict || 'destination' in record.target) return null
  return record.target
}

export function syncDetails(raw: string | null) {
  if (raw === null) return null
  const record = decode(raw)
  const conflict = record?.conflict
  // Older records only have display text. Never infer a retry destination from it.
  const legacy = raw.startsWith('Conflict during ') ? raw : null
  return {
    ...(record && 'destination' in record.target ? {
      destination: record.target.destination,
      baseTaskId: record.target.taskId,
    } : {}),
    ...(record && 'completedHead' in record
      ? { completed: true, canSave: !!record.completedHead }
      : {}),
    conflict,
    resolvingBase: record?.resolvingBase,
    picker: record?.picker,
    canMerge: !record?.resolvingBase && conflict?.in_progress === 'rebase' && !!record?.stoppedHead,
    detail: conflict
      ? 'Conflict during ' +
        conflict.in_progress +
        (conflict.files.length ? ': ' + conflict.files.join(', ') : '.')
      : legacy,
  }
}

// A failed draft save leaves the local edit in place for a retry.
export function resolutionDraftText(existing: string, prompt: string) {
  if (!existing || existing === prompt) return prompt
  const suffix = '\n\n' + prompt
  return existing.endsWith(suffix) ? existing : existing + suffix
}

type DraftStore = ReturnType<typeof createComposerDraftStore>

/** A save can finish without writing after disconnect or a settings change.
 * Only hand off the conflict if the intended draft still contains the prompt. */
export async function saveResolutionDraft(
  store: DraftStore,
  target: Parameters<DraftStore['edit']>[0],
  prompt: string,
  recheck?: () => Promise<void>,
) {
  if (recheck) await recheck()
  const { id } = target
  const status = store.status
  if (status !== 'ready' && status !== 'disabled')
    throw new Error('Drafts are not ready.')
  function requireIdle() {
    if (store.sending[id] || store.uncertain[id])
      throw new Error('Finish the pending message before resolving in chat.')
  }
  requireIdle()
  const persistent = status === 'ready' && !target.incognito
  const existing = store.drafts[id]
  const text = resolutionDraftText(existing?.draft.text ?? '', prompt)
  // A retry after a confirmed save can reuse the prompt. A failed save
  // still has a dirty slot and will be flushed below.
  if (!existing || existing.draft.text !== text || existing.incognito !== Boolean(target.incognito))
    store.edit(target, text)
  // A send can start or another edit can restore identical text during either await.
  const version = store.drafts[id]?.version
  if (persistent) await store.save(target)
  if (recheck) await recheck()
  requireIdle()
  const slot = store.drafts[id]
  if (store.status !== status || slot?.draft.text !== text || slot.version !== version ||
      (persistent && slot.dirty))
    throw new Error('Could not confirm the resolution draft. Check the draft before retrying.')
}

export function syncResolutionPrompt(raw: string | null, locale: DesktopLocale = 'en'): string | null {
  if (!raw) return null
  const record = decode(raw)
  const kind = record?.conflict?.in_progress ??
    (raw.startsWith('Conflict during merge')
      ? 'merge'
      : raw.startsWith('Conflict during rebase') ? 'rebase' : null)
  if (!kind) return null
  const target = record?.target
  return conflictPrompt(locale, kind, target && 'destination' in target ? target : undefined)
}

export function replaceSyncRecord(
  storage: Storage,
  key: string,
  expected: string | null,
  next: string | null,
) {
  if (storage.getItem(key) !== expected)
    throw new Error('The pending sync changed. Check the checkout.')
  if (next === null) storage.removeItem(key)
  else storage.setItem(key, next)
}

async function branchIdentity(client: WakuClient, cwd: string) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
  })
  return response.type === 'workspace' && response.result.type === 'branchMetadata'
    ? response.result.snapshot
    : null
}

export async function checkPickerConflict(client: WakuClient, cwd: string, raw: string) {
  const record = decode(raw)
  if (!record?.picker || !record.conflict || 'destination' in record.target)
    throw new Error('The selected sync conflict changed.')
  await checkStoppedCheckout(client, cwd, record)
}

async function mergeHead(client: WakuClient, cwd: string, branch: string) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base: null },
  })
  if (response.type !== 'workspace' || response.result.type !== 'gitPanel') return
  const snapshot = response.result.snapshot
  return snapshot?.branch === branch ? snapshot.head : undefined
}

async function checkStoppedCheckout(
  client: WakuClient,
  cwd: string,
  record: SyncRecord,
  abort = false,
) {
  // A stopped merge stays on the named branch. Its name alone can also
  // describe a later commit after the user resolved the original conflict.
  if (record.conflict?.in_progress === 'merge' && record.stoppedHead) {
    if (await mergeHead(client, cwd, record.target.branch) !== record.stoppedHead)
      throw new Error('The checkout no longer matches the stopped sync.')
    return
  }
  const identity = await branchIdentity(client, cwd)
  if (!identity || !record.conflict || (record.conflict.in_progress === 'rebase'
    ? identity.current !== null || !identity.detached_head ||
      (record.stoppedHead ? identity.detached_head !== record.stoppedHead : !abort)
    : identity.current !== record.target.branch || identity.detached_head))
    throw new Error('The checkout no longer matches the stopped sync.')
}

/** Handing a base conflict to chat commits the linked tasks to the new base.
 * Keep a retryable record across partial sidebar saves and draft failures. */
export async function resolveSyncInChat(
  client: WakuClient,
  cwd: string,
  storage: Storage,
  key: string,
  record: string,
  current: (destination?: string) => boolean,
  prepareDraft: (
    prompt: string,
    destination: string | undefined,
    current: () => boolean,
    recheck: () => Promise<void>,
  ) => Promise<void>,
  locale: DesktopLocale = 'en',
) {
  const prompt = syncResolutionPrompt(record, locale)
  if (!prompt) throw new Error('The pending conflict changed.')
  const sync = decode(record)
  const target = sync && 'destination' in sync.target ? sync.target : null
  let raw = record
  let saving = !!sync?.resolvingBase
  const active = () => client.connected && current(saving ? target?.destination : undefined) &&
    storage.getItem(key) === raw
  function requireCurrent() {
    if (!active())
      throw new Error('The selected checkout or pending sync changed.')
  }
  async function recheck() {
    requireCurrent()
    if (sync) await checkStoppedCheckout(client, cwd, sync)
    requireCurrent()
  }
  await recheck()
  if (!target || target.destination === target.original)
    return prepareDraft(prompt, undefined, active, recheck)
  if (!target.destination || target.destination === target.branch)
    throw new Error('The checkout no longer matches the stopped base change.')

  await saveBase(client, cwd, target, () => {
    requireCurrent()
    if (!saving) {
      const next = JSON.stringify({ ...sync, resolvingBase: true })
      replaceSyncRecord(storage, key, raw, next)
      raw = next
      saving = true
    }
  })
  requireCurrent()
  await prepareDraft(prompt, target.destination, active, recheck)
  replaceSyncRecord(storage, key, raw, null)
}

type Action =
  | { kind: 'base'; target: BaseTarget }
  | { kind: 'sync'; reviewed: GitPanelSnapshot; strategy?: 'merge' | 'rebase'; picker?: string }
  | { kind: 'abort' | 'merge' | 'save'; record: string }

// Only the final identity read may outlive a panel, never an abort or retry.
export async function recordSyncConflict(
  client: WakuClient,
  cwd: string,
  storage: Storage,
  key: string,
  expected: string | null,
  record: SyncRecord,
  canInspect: () => boolean,
) {
  const raw = JSON.stringify(record)
  replaceSyncRecord(storage, key, expected, raw)
  const sameAttempt = () => client.connected && canInspect() && storage.getItem(key) === raw
  if (!record.conflict || record.stoppedHead || !sameAttempt()) return
  if (record.conflict.in_progress === 'merge') {
    // Base push recovery can report a conflict without a prior panel snapshot.
    const head = await mergeHead(client, cwd, record.target.branch).catch(() => undefined)
    if (head && sameAttempt())
      replaceSyncRecord(storage, key, raw, JSON.stringify({ ...record, stoppedHead: head }))
    return
  }
  const branch = await branchIdentity(client, cwd).catch(() => null)
  if (branch?.current === null && branch.detached_head && sameAttempt())
    replaceSyncRecord(storage, key, raw, JSON.stringify({ ...record, stoppedHead: branch.detached_head }))
}

export async function runGitSync(
  client: WakuClient,
  cwd: string,
  base: string | null,
  action: Action,
  storage: Storage,
  key: string,
  current: () => boolean,
  { canInspectConflict = current, locale = 'en', verifyRoot }: {
    verifyRoot?: () => Promise<boolean>
    canInspectConflict?: () => boolean
    locale?: DesktopLocale
  } = {},
) {
  let raw = 'record' in action ? action.record : null
  function requireCurrent() {
    if (!current() || !client.connected || storage.getItem(key) !== raw)
      throw new Error('The selected checkout or pending sync changed.')
  }
  function update(next: string | null) {
    replaceSyncRecord(storage, key, raw, next)
    raw = next
  }
  requireCurrent()
  const previous = raw ? decode(raw) : null
  if (previous?.picker && !previous.conflict)
    throw new Error('Check the base checkout before clearing the unconfirmed sync.')
  if (previous?.resolvingBase)
    throw new Error('Finish saving the base branch with Resolve in chat.')
  if (
    action.kind === 'merge' &&
    (!previous?.stoppedHead || previous.conflict?.in_progress !== 'rebase')
  )
    throw new Error('Only a stopped rebase can be retried as a merge.')
  if (action.kind === 'save') {
    if (!previous?.completedHead || !('destination' in previous.target))
      throw new Error('No confirmed base change to save.')
    const target = previous.target
    const identity = await branchIdentity(client, cwd)
    if (
      identity?.current !== target.branch ||
      identity.detached_head ||
      (await readCommitHead(client, cwd)) !== previous.completedHead
    )
      throw new Error('The checkout changed since Git finished. Review the worktree.')
    requireCurrent()
    await saveBase(client, cwd, target, requireCurrent)
    update(null)
    return 'Saved base branch ' + target.destination
  }
  if (previous && 'completedHead' in previous)
    throw new Error('Git already completed this base change.')
  const change =
    action.kind === 'base'
      ? action.target
      : action.kind === 'merge' && previous && 'destination' in previous.target
        ? previous.target
        : null
  if (change) {
    if (change.original !== base) throw new Error('The base changed.')
    await checkBaseOwner(client, cwd, change)
    requireCurrent()
  }
  if ('record' in action) {
    if (previous?.conflict) await checkStoppedCheckout(client, cwd, previous, true)
    requireCurrent()
    if (verifyRoot && !(await verifyRoot())) throw new Error('The terminal checkout changed.')
    requireCurrent()
    if (previous?.conflict) {
      // Once an abort has been dispatched, an interrupted request is not retryable as a rebase conflict.
      update(JSON.stringify({ attempt: crypto.randomUUID(), target: previous.target }))
    }
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'abortSync', cwd },
    })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('The daemon did not confirm that sync was aborted.')
    // The confirmed abort ends the previous attempt. Record a new one only
    // after the merge retry passes its own preflight.
    update(null)
    if (action.kind === 'abort') return 'Sync aborted.'
  }
  requireCurrent()
  const target =
    action.kind === 'sync'
      ? { branch: action.reviewed.branch, upstream: action.reviewed.upstream?.name ?? '' }
      : (change ?? previous?.target)
  const check = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  requireCurrent()
  const snapshot =
    check.type === 'workspace' && check.result.type === 'gitPanel' ? check.result.snapshot : null
  if (
    !target ||
    !snapshot ||
    snapshot.branch !== target.branch ||
    (!('destination' in target) &&
      (!target.upstream || snapshot.upstream?.name !== target.upstream)) ||
    (action.kind === 'sync' && snapshot.origin_url !== action.reviewed.origin_url)
  ) {
    throw new Error('The branch or upstream changed. Review the checkout before syncing.')
  }
  const rebaseCurrent = change !== null && change.original === change.destination
  if (rebaseCurrent && action.kind === 'base') {
    const status = await client.request({
      type: 'workspace',
      operation: { type: 'inspectCheckoutStatus', cwd, base: null },
    })
    requireCurrent()
    if (status.type !== 'workspace' || status.result.type !== 'checkoutStatus')
      throw new Error('Could not check worktree status.')
    if (status.result.status?.uncommitted_changes)
      throw new Error(desktopText(locale, 'git_panel.rebase_worktree_dirty'))
  }
  // An acknowledged abort belongs to the previous operation. Check the
  // terminal again before creating a new receipt for a merge retry.
  if (verifyRoot && !(await verifyRoot())) throw new Error('The terminal checkout changed.')
  requireCurrent()
  const attempt = crypto.randomUUID()
  update(JSON.stringify({ attempt, target }))
  requireCurrent()
  const strategy =
    action.kind === 'sync'
      ? (action.strategy ?? 'rebase')
      : action.kind === 'merge'
        ? 'merge'
        : 'rebase'
  const reply = await client.request({
    type: 'workspace',
    operation: change
      ? {
          type: 'rebaseOnto',
          cwd,
          base: change.destination,
          onto: strategy === 'merge' || rebaseCurrent ? null : change.original,
          strategy,
        }
      : { type: 'pullUpstream', cwd, strategy },
  })
  if (
    reply.type !== 'workspace' ||
    (reply.result.type !== 'pull' && reply.result.type !== 'rebase') ||
    reply.result.type !== (change ? 'rebase' : 'pull')
  )
    throw new Error('The daemon did not confirm the sync.')
  const outcome = reply.result.outcome
  if (typeof outcome === 'object' && 'conflict' in outcome) {
    const picker = action.kind === 'sync' ? action.picker : previous?.picker
    const stoppedHead = outcome.conflict.in_progress === 'merge' ? snapshot.head : undefined
    const record = { attempt, target, conflict: outcome.conflict, picker, stoppedHead }
    await recordSyncConflict(client, cwd, storage, key, raw, record, canInspectConflict)
    return null
  }
  if (change) {
    if (
      typeof outcome !== 'object' ||
      !('rebased' in outcome) ||
      outcome.rebased.base !== change.destination
    )
      throw new Error('Unexpected rebase result.')
    if (rebaseCurrent) {
      update(null)
      return desktopText(locale, 'git_panel.rebased_onto', { base: change.destination })
    }
    // Once Git confirms the change, even an interrupted metadata save must never offer abort.
    update(JSON.stringify({ attempt, target: change, completedHead: null }))
    try {
      requireCurrent()
      const completedHead = await readCommitHead(client, cwd)
      requireCurrent()
      if (!completedHead) throw new Error('Could not verify the rebased HEAD.')
      update(JSON.stringify({ attempt, target: change, completedHead }))
      await saveBase(client, cwd, change, requireCurrent)
    } catch (error) {
      throw new Error(
        'Git completed but task metadata may be stale. ' +
          (error instanceof Error ? error.message : ''),
      )
    }
    update(null)
    return desktopText(locale, 'git_panel.rebased_onto', { base: change.destination })
  }
  if (outcome !== 'clean' && !(typeof outcome === 'object' && 'upToDate' in outcome &&
      'upstream' in target && outcome.upToDate.upstream === target.upstream))
    throw new Error('The daemon did not confirm the expected upstream.')
  update(null)
  return 'Sync completed.'
}
