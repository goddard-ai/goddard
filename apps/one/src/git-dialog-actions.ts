import { gitRoot } from './git-file-content'
import { recordOperation } from './action-journal'
import { generationInvocation, generationProviders, pinnedModel, preferredModel } from './generation-invocation'
import { invalidateCheckout } from './workspace-invalidation'
import { desktopText, requestText, type DesktopLocale } from './desktop-language'
import { watchCommitReview } from './git-commit-visit'
import { requireClearGitJournal, watchGitCheckout } from './git-operation'
import { sidebarCatalogModel } from './sidebar-model-detail'
import type { AgentSession, CommitSnapshot, ProviderModel, WakuClient } from '@waku/client'
import {
  acknowledgeCommit,
  clearCommitIntent,
  parseCommitIntent,
  readCommitHead,
  readCommitTip,
  recoverCommitDraft,
  saveCommitIntent,
} from './git-commit-journal'
import {
  commitReviewChecks,
  finishCommitReviews,
  mountedCommitReviews,
  verifyReviewedPatch,
  type ReviewedPatch,
} from './git-reviewed-patch'
import { readWorkspaceReview } from './workspace-review-data'
import { reviewTotals } from './workspace-review-summary'
import { captureCommitBaseline, verifyCommitBaseline, type CommitBaseline } from './git-commit-baseline'
import { gitPanelPrimary } from './git-panel-primary'
import { matchesCommitScope } from './git-commit-scope'
import { pushReviewedBranch, samePushTarget, verifyReviewedPush } from './git-push'

export type CommitContext = {
  generationModels?: readonly ProviderModel[]
  client: WakuClient
  cwd: string
  base: string | null
  task: AgentSession | null
  checkout: string
  current: () => boolean
  verifyRoot?: () => Promise<boolean>
}
export type CommitAction = 'generate' | 'commit' | 'both' | 'push'

async function panel({ client, cwd, base }: CommitContext) {
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  if (result.type !== 'workspace' || result.result.type !== 'gitPanel' || !result.result.snapshot)
    throw new Error('Could not load the checkout.')
  return result.result.snapshot
}

// A missing reply can mean the commit succeeded. Read the latest history
// without generating, pushing, or replaying the original request.
export async function loadCommitRecovery(context: CommitContext, receipt: string, storage: Storage) {
  const { client, cwd, checkout, task } = context
  const key = 'goddard.one.pending-commit:' + checkout
  const visit = watchCommitReview({
    ...context,
    current: () => context.current() && storage.getItem(key) === receipt,
  })
  try {
    const changed = 'The checkout or pending commit changed. Reopen the dialog to review it.'
    if (!visit.current()) throw new Error(changed)
    if (context.verifyRoot && (!(await context.verifyRoot()) || !visit.current())) throw new Error(changed)
    const [tip, snapshot] = await Promise.all([readCommitTip(client, cwd), panel(context)])
    if (!visit.current() || (snapshot.head && tip !== undefined && tip?.sha !== snapshot.head))
      throw new Error(changed)
    const intent = task?.id && !task.incognito ? parseCommitIntent(receipt, task.id) : null
    return {
      intent,
      branch: snapshot.branch,
      target: {
        branch: snapshot.branch,
        origin_url: snapshot.origin_url,
        can_push: snapshot.can_push,
        upstream: snapshot.upstream,
      },
      head: tip === undefined ? snapshot.head : tip?.sha ?? null,
      subject: intent ? tip?.subject : undefined,
    }
  } finally {
    visit.stop()
  }
}

export async function loadCommitReview(context: CommitContext, requireHistory = false) {
  const visit = watchCommitReview(context)
  try {
    return await readCommitReview({ ...context, current: visit.current }, requireHistory)
  } finally {
    visit.stop()
  }
}

async function readCommitReview(context: CommitContext, requireHistory: boolean) {
  function check() {
    if (!context.current()) throw new Error('The checkout changed. Reopen the dialog to review it.')
  }
  check()
  if (context.verifyRoot) {
    if (!(await context.verifyRoot())) throw new Error('The terminal checkout changed. Reopen the dialog to review it.')
    check()
  }
  const [reviewed, result] = await Promise.all([
    panel(context),
    context.client.request({
      type: 'workspace',
      operation: { type: 'inspectCommit', cwd: context.cwd },
    }),
  ])
  check()
  if (
    result.type !== 'workspace' ||
    result.result.type !== 'commitSnapshot' ||
    !result.result.snapshot ||
    result.result.snapshot.branch !== reviewed.branch ||
    result.result.snapshot.has_staged !== (reviewed.staged.length > 0) ||
    result.result.snapshot.has_unstaged !== (reviewed.unstaged.length > 0) ||
    result.result.snapshot.can_push !== reviewed.can_push
  )
    throw new Error('The branch or changes could not be confirmed. Reopen the dialog to review them.')
  // A working-copy edit can preserve the entire status projection. Keep the
  // patch in this dialog only. A failed read must still allow staged-only
  // commits and standalone pushes.
  // Both diff sources run git write-tree. Serialize them to avoid index lock contention.
  const baseline = await captureCommitBaseline(context.client, context.cwd, reviewed, requireHistory)
  check()
  const workingPatch = reviewed.unstaged.length
    ? await readWorkspaceReview(context.client, context.cwd, 'unstaged').then(
        data => ({ data }),
        () => null,
      )
    : null
  check()
  const counts = commitCounts(result.result.snapshot, reviewed, workingPatch)
  return { ...baseline, workingPatch, counts }
}

function commitCounts(
  snapshot: CommitSnapshot,
  reviewed: CommitBaseline['reviewed'],
  working: ReviewedPatch | null,
) {
  if (!working) return snapshot
  const { patch, numstat } = working.data
  if (!patch && !numstat) return {
    ...snapshot,
    has_unstaged: false,
    additions: snapshot.staged_additions,
    deletions: snapshot.staged_deletions,
  }
  if (!numstat) return snapshot
  // With an index, use Git's net tracked totals so a later edit can undo
  // a staged change. Only the project review includes new untracked files.
  if (!snapshot.has_staged) {
    const { additions, deletions } = reviewTotals(numstat)
    return { ...snapshot, additions, deletions }
  }
  const untracked = new Set(reviewed.unstaged.filter(file => file.untracked).map(file => file.path))
  if (!untracked.size) return snapshot
  const { additions } = reviewTotals(numstat, untracked)
  return { ...snapshot, additions: snapshot.additions + additions }
}

// Match the same fields as verifyReviewedPatch without keeping file contents
// in the recovery journal. An absent patch is distinct from a clean tree.
async function workingRevision(review: CommitReview) {
  if (!review.reviewed.unstaged.length) return 'clean'
  if (!review.workingPatch) return undefined
  const { patch, numstat, completeContext } = review.workingPatch.data
  const bytes = new TextEncoder().encode(JSON.stringify([patch, numstat, completeContext]))
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')
}

async function attemptWorkingRevision(context: CommitContext, review: CommitReview, include: boolean) {
  if (!include || !context.task?.id || context.task.incognito) return undefined
  return workingRevision(review)
}

type Recovery = Awaited<ReturnType<typeof loadCommitRecovery>>

// Acknowledging a receipt does not authorize a retry. Rebuild both patch
// baselines before offering any actions on the checkout the user inspected.
export async function resumeCommitReview(
  context: CommitContext,
  recovery: Recovery,
  storage: Storage,
  receipt: string,
) {
  const { review, head } = await refreshCommitReview(
    context, recovery, storage, receipt, async scope => {
      const review = await readCommitReview(scope, true)
      const expected = recovery.intent?.workingRevisionBefore
      const matchesWorking = !expected || expected === (await workingRevision(review))
      return { ...review, matchesWorking }
    },
  )
  if (!review.matchesWorking) return { review, message: '', include: false }
  const { branch, staged_revision } = review.reviewed
  return { review, ...recoverCommitDraft(recovery.intent, context.task, head, branch, staged_revision) }
}

// Only interrupted Commit All drafts need a working-copy read in the panel.
export async function resumePanelCommitReview(
  context: CommitContext,
  baseline: CommitBaseline,
  storage: Storage,
  receipt: string,
  displayedSync: string | null = null,
) {
  const head = baseline.reviewed.head ?? baseline.historyHead
  const intent = context.task?.id && !context.task.incognito
    ? parseCommitIntent(receipt, context.task.id)
    : null
  const { review } = await refreshCommitReview(
    context, { target: baseline.reviewed, head }, storage, receipt,
    async scope => {
      const next = await captureCommitBaseline(scope.client, scope.cwd, await panel(scope), true)
      const expected = intent?.workingRevisionBefore
      if (!expected) return { ...next, recoveredIntent: intent }
      if (!scope.current()) throw new Error('The checkout changed during recovery.')
      const workingPatch = next.reviewed.unstaged.length
        ? await readWorkspaceReview(scope.client, scope.cwd, 'unstaged').then(
            data => ({ data }),
            () => null,
          )
        : null
      const revision = await workingRevision({ ...next, workingPatch })
      return { ...next, recoveredIntent: revision === expected ? intent : null }
    },
    // The panel can show both receipts. Sync recovery itself requires a clear
    // commit journal, so allow confirming history without dismissing that sync.
    displayedSync,
  )
  return review
}

async function refreshCommitReview<T extends CommitBaseline>(
  context: CommitContext,
  recovery: { target: Recovery['target']; head: CommitBaseline['historyHead'] },
  storage: Storage,
  receipt: string,
  load: (context: CommitContext) => Promise<T>,
  displayedSync: string | null = null,
) {
  if (recovery.head === undefined) throw new Error('Refresh the checkout to verify commit history.')
  const { checkout } = context
  const visit = watchCommitReview({
    ...context,
    current: () => context.current() &&
      storage.getItem('goddard.one.pending-commit:' + checkout) === receipt &&
      storage.getItem('goddard.one.pending-sync:' + checkout) === displayedSync,
  })
  const changed = 'The checkout changed during recovery. Review the latest history before continuing.'
  try {
    if (!visit.current()) throw new Error(changed)
    const review = await load({ ...context, current: visit.current })
    if (context.verifyRoot && (!visit.current() || !(await context.verifyRoot())))
      throw new Error(changed)
    const head = review.reviewed.head ?? review.historyHead
    if (!visit.current() || !samePushTarget(recovery.target, review.reviewed) ||
        head !== recovery.head)
      throw new Error(changed)
    // Keep the original receipt blocking other mutations until all reads succeed.
    // A disconnect or a closed review must leave the draft available on reopen.
    const result = acknowledgeCommit(checkout, receipt, visit.current, storage)
    if (result.error) throw new Error(result.error)
    return { review, head }
  } finally {
    visit.stop()
  }
}

export function commitAction(action: CommitAction, message: string) {
  return action !== 'push' && !message.trim() ? 'generate' : action
}

type CommitReview = CommitBaseline & { workingPatch: ReviewedPatch | null }

async function inspectCommitReview(
  context: CommitContext,
  review: CommitReview,
  include: boolean,
  reviews: readonly ReviewedPatch[],
  generating: boolean,
  locale: DesktopLocale,
) {
  const { client, cwd, current } = context
  const { reviewed, workingPatch } = review
  if (!current()) throw new Error('The selected checkout changed.')
  const head =
    generating && review.historyHead === undefined ? undefined : await readCommitHead(client, cwd)
  if (!current()) throw new Error('The selected checkout changed.')
  const headBefore = await verifyCommitBaseline(client, cwd, review, head)
  if (!current()) throw new Error('The selected checkout changed.')
  if (include && reviewed.unstaged.length) {
    if (!workingPatch)
      throw new Error(
        'Could not verify unstaged changes. Reopen the dialog or commit staged changes only.',
      )
    if (!reviewed.staged.length && !workingPatch.data.patch && !workingPatch.data.numstat)
      throw new Error(desktopText(locale, 'commit.no_changes'))
    await verifyReviewedPatch(client, cwd, workingPatch, true, true)
    if (!current()) throw new Error('The selected checkout changed.')
  }
  const hasUnstaged = reviewed.unstaged.length > 0
  // Combined diffs cover the project, while Git commits the entire index.
  // Only discard older staged checks if the project spans the checkout.
  let checks = commitReviewChecks(reviews, include, hasUnstaged, reviewed.staged.length > 0)
  const combined = checks.findIndex(patch => patch.data.source === 'uncommitted')
  if (combined >= 0 && combined + 1 < checks.length) {
    const root = await gitRoot(client, cwd).catch(() => null)
    if (!current()) throw new Error('The selected checkout changed.')
    if (root === cwd) checks = checks.slice(0, combined + 1)
  }
  for (const patch of checks) {
    await verifyReviewedPatch(client, cwd, patch, include, hasUnstaged)
    if (!current()) throw new Error('The selected checkout changed.')
  }
  const next = await panel(context)
  // An external git init can change which repository owns a terminal
  // directory while the original parent still matches every patch and HEAD.
  if (context.verifyRoot && (!current() || !(await context.verifyRoot())))
    throw new Error('The terminal checkout changed. Reopen Git to review it.')
  return { next, headBefore }
}

// Unlike the dialog, the panel can generate and commit in one action. Check
// after provider discovery, then recheck before accepting the generated text.
export async function preparePanelCommit(
  context: CommitContext,
  review: CommitReview,
  reviews: readonly ReviewedPatch[],
  include: boolean,
  message: string,
  refresh: () => void,
  locale: DesktopLocale = 'en',
) {
  const { current } = context
  async function verify(generating: boolean) {
    const { next, headBefore } = await inspectCommitReview(
      context,
      review,
      include,
      reviews,
      generating,
      locale,
    )
    if (!current()) throw new Error('The selected checkout changed.')
    if (
      gitPanelPrimary(next) !== (include ? 'confirm-all' : 'commit') ||
      !matchesCommitScope(review.reviewed, next, include)
    ) {
      refresh()
      throw new Error(
        'Could not confirm the same branch, commit, and changes. Review them before committing.',
      )
    }
    return headBefore
  }

  const subject =
    message.trim() || (await generateSubject(context, include, locale, () => verify(true)))
  const workingRevisionBefore = await attemptWorkingRevision(context, review, include)
  const headBefore = await verify(false)
  return { subject, headBefore, workingRevisionBefore }
}

async function generateSubject(
  { client, cwd, task, current, generationModels }: CommitContext,
  include: boolean,
  locale: DesktopLocale,
  beforeGenerate: () => Promise<unknown>,
) {
  const unavailable = desktopText(locale, 'commit.agent_unavailable')
  const invocation = await generationInvocation(client, task, unavailable, current, generationModels)
  await beforeGenerate()
  if (!current()) throw new Error('The selected checkout changed.')
  const reply = await client.request({
    type: 'workspace',
    operation: {
      type: 'generateCommitMessage',
      cwd,
      include_unstaged: include,
      invocation,
    },
  })
  if (!current()) throw new Error('The selected checkout changed.')
  if (
    reply.type !== 'workspace' ||
    reply.result.type !== 'commitMessage' ||
    !reply.result.message.trim()
  )
    throw new Error('Could not generate a commit message.')
  return reply.result.message.trim()
}

// A failed reply may follow a successful push. Update only the availability
// of Push, keeping the original patch and destination for a separate retry.
export async function refreshPushAvailability(
  context: CommitContext,
  review: Awaited<ReturnType<typeof loadCommitReview>>,
  storage: Storage,
) {
  const { client, checkout, cwd, base } = context
  const visit = watchGitCheckout(client, () => {
    if (!client.connected || !context.current()) return false
    requireClearGitJournal(storage, checkout)
    return true
  })
  try {
    if (visit.current()) {
      await verifyReviewedPush(client, cwd, base, review, visit.current)
      if (visit.current()) return review
    }
  } catch {
    // Preserve the original push error when the follow-up read fails.
  } finally {
    visit.stop()
  }
  return { ...review, counts: { ...review.counts, can_push: false } }
}

export async function runCommitAction(
  context: CommitContext,
  review: CommitReview,
  requested: CommitAction,
  message: string,
  include: boolean,
  storage: Storage,
  locale: DesktopLocale = 'en',
) {
  const { reviewed } = review
  const { client, cwd, task, base, checkout } = context
  const visit = watchGitCheckout(client, () => {
    if (!client.connected || !context.current()) return false
    requireClearGitJournal(storage, checkout)
    return true
  })
  const { current } = visit
  const action = commitAction(requested, message)
  try {
    const key = 'goddard.one.pending-commit:' + checkout
    if (!current()) throw new Error('Check the checkout and pending Git operations.')
    if (context.verifyRoot && (!(await context.verifyRoot()) || !current()))
      throw new Error('The terminal checkout changed. Reopen the dialog to review it.')
    if (action === 'push') {
      await pushReviewedBranch(client, cwd, base, review, current, 'standalone', context.verifyRoot)
      recordOperation(client, task, 'push')
      return { notice: desktopText(locale, 'commit.pushed') }
    }
    const owner = mountedCommitReviews(context)
    const reviews = owner?.current
    const reviewCurrent = () => {
      if (mountedCommitReviews(context) !== owner || owner?.current !== reviews)
        throw new Error('The review changed. Check the changes before committing.')
      return current()
    }
    const scope = { ...context, current: reviewCurrent }
    async function verify() {
      const checked = await inspectCommitReview(
        scope,
        review,
        include,
        reviews ?? [],
        action === 'generate',
        locale,
      )
      if (!reviewCurrent() || !matchesCommitScope(reviewed, checked.next, include))
        throw new Error('The checkout changed after review. Reopen the dialog before committing.')
      return checked
    }
    if (action === 'generate') {
      const subject = await generateSubject(scope, include, locale, verify)
      // The provider can outlive the reviewed index or working copy.
      // Keep the existing draft until its replacement still matches the scope.
      await verify()
      return { subject }
    }
    const workingRevisionBefore = await attemptWorkingRevision(context, review, include)
    const { next, headBefore } = await verify()
    if (!reviewCurrent()) throw new Error('The selected checkout changed.')
    const push = action === 'both'
    if (push && !samePushTarget(reviewed, next))
      throw new Error('The push target changed. Review the branch and remote.')
    const receipt = saveCommitIntent(
      storage,
      key,
      message.trim(),
      include,
      !task || !!task.incognito,
      headBefore,
      push,
      task?.id,
      reviewed.branch,
      reviewed.staged_revision,
      workingRevisionBefore,
    )
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'commit', cwd, message: message.trim(), include_unstaged: include, push },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'ack')
      throw new Error('The daemon did not confirm the commit.')
    if (owner && reviews) finishCommitReviews(owner, reviews, include)
    recordOperation(client, task, 'commit')
    if (push) recordOperation(client, task, 'push')
    if (!clearCommitIntent(storage, key, receipt))
      throw new Error('Commit confirmed. Another pending commit needs review.')
    return {
      notice: desktopText(locale, push ? 'commit.committed_and_pushed' : 'commit.committed'),
    }
  } finally {
    visit.stop()
    if (action !== 'generate') invalidateCheckout(client, cwd, task?.id)
  }
}

export function generationLabel(
  task: Pick<AgentSession, 'provider' | 'model'>,
  models: readonly ProviderModel[],
  locale: DesktopLocale,
) {
  const id = pinnedModel(task.provider) ?? task.model ?? preferredModel(models)
  const match = id && sidebarCatalogModel(models, id, task.provider)?.model
  const label = match ? requestText(locale, match.name_i18n ?? undefined, match.name) : id
  return [generationProviders[task.provider], label].filter(Boolean).join(' · ')
}
