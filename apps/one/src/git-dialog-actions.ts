import { invalidateTaskWorkspace } from './workspace-invalidation'
import { desktopText, type DesktopLocale } from './desktop-language'
import { pendingGitOperation, requireClearGitJournal, watchGitCheckout } from './git-operation'
import type { AgentSession, WakuClient } from '@waku/client'
import {
  acknowledgeCommit,
  clearCommitIntent,
  parseCommitIntent,
  readCommitHead,
  readCommitTip,
  recoverCommitDraft,
  saveCommitIntent,
} from './git-commit-journal'
import { verifyReviewedPatch, type ReviewedPatch } from './git-reviewed-patch'
import { readWorkspaceReview } from './workspace-review-data'
import { captureCommitBaseline, verifyCommitBaseline, type CommitBaseline } from './git-commit-baseline'
import { matchesCommitScope } from './git-commit-scope'
import { pushReviewedBranch, samePushTarget } from './git-push'

export type CommitContext = {
  client: WakuClient
  cwd: string
  base: string | null
  task: AgentSession | null
  checkout: string
  current: () => boolean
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
  const visit = watchGitCheckout(client, () =>
    client.connected && context.current() && !pendingGitOperation(checkout) &&
    storage.getItem(key) === receipt,
  )
  try {
    const changed = 'The checkout or pending commit changed. Reopen the dialog to review it.'
    if (!visit.current()) throw new Error(changed)
    const [tip, snapshot] = await Promise.all([readCommitTip(client, cwd), panel(context)])
    if (!visit.current() || (snapshot.head && tip !== undefined && tip?.sha !== snapshot.head))
      throw new Error(changed)
    const intent = task && !task.incognito ? parseCommitIntent(receipt, task.id) : null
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
  const [reviewed, result] = await Promise.all([
    panel(context),
    context.client.request({
      type: 'workspace',
      operation: { type: 'inspectCommit', cwd: context.cwd },
    }),
  ])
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
  const workingPatch = reviewed.unstaged.length && context.current()
    ? await readWorkspaceReview(context.client, context.cwd, 'unstaged').then(
        data => ({ data }),
        () => null,
      )
    : null
  return { ...baseline, workingPatch, counts: result.result.snapshot }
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
    context, recovery, storage, receipt, scope => loadCommitReview(scope, true),
  )
  return { review, ...recoverCommitDraft(recovery.intent, context.task, head, review.reviewed.branch) }
}

// The panel already shows the checkout and does not need the dialog's
// counts or working-copy patch. Refresh only the baseline it will use.
export async function resumePanelCommitReview(
  context: CommitContext,
  baseline: CommitBaseline,
  storage: Storage,
  receipt: string,
) {
  const head = baseline.reviewed.head ?? baseline.historyHead
  const { review } = await refreshCommitReview(
    context, { target: baseline.reviewed, head }, storage, receipt,
    async scope => captureCommitBaseline(scope.client, scope.cwd, await panel(scope), true),
  )
  return review
}

async function refreshCommitReview<T extends CommitBaseline>(
  context: CommitContext,
  recovery: { target: Recovery['target']; head: CommitBaseline['historyHead'] },
  storage: Storage,
  receipt: string,
  load: (context: CommitContext) => Promise<T>,
) {
  if (recovery.head === undefined) throw new Error('Refresh the checkout to verify commit history.')
  const { client, checkout } = context
  const visit = watchGitCheckout(client, () =>
    client.connected && context.current() && !pendingGitOperation(checkout) &&
    storage.getItem('goddard.one.pending-commit:' + checkout) === receipt &&
    storage.getItem('goddard.one.pending-sync:' + checkout) === null,
  )
  const changed = 'The checkout changed during recovery. Review the latest history before continuing.'
  try {
    if (!visit.current()) throw new Error(changed)
    const review = await load({ ...context, current: visit.current })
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

export async function generateSubject(
  client: WakuClient,
  cwd: string,
  task: AgentSession | null,
  include: boolean,
  current: () => boolean,
  locale: DesktopLocale = 'en',
) {
  const unavailable = desktopText(locale, 'commit.agent_unavailable')
  if (!task) throw new Error(unavailable)
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  if (!current()) throw new Error('The selected checkout changed.')
  const probe = await client.request({
    type: 'probeProvider',
    provider: task.provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
    discoverModels: false,
    probeVersion: false,
  })
  if (probe.type !== 'providerProbe' || !probe.probe.installed || !probe.probe.path)
    throw new Error(unavailable)
  if (!current()) throw new Error('The selected checkout changed.')
  const reply = await client.request({
    type: 'workspace',
    operation: {
      type: 'generateCommitMessage',
      cwd,
      include_unstaged: include,
      invocation: {
        provider: task.provider,
        binary: probe.probe.path,
        model: task.model ?? null,
        reasoning_effort: task.reasoning_effort ?? null,
      },
    },
  })
  if (
    reply.type !== 'workspace' ||
    reply.result.type !== 'commitMessage' ||
    !reply.result.message.trim()
  )
    throw new Error('Could not generate a commit message.')
  return reply.result.message.trim()
}

export async function runCommitAction(
  context: CommitContext,
  review: CommitBaseline & { workingPatch: ReviewedPatch | null },
  requested: CommitAction,
  message: string,
  include: boolean,
  storage: Storage,
  locale: DesktopLocale = 'en',
) {
  const { reviewed, workingPatch } = review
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
    if (action === 'push') {
      await pushReviewedBranch(client, cwd, base, review, current)
      return { notice: desktopText(locale, 'commit.pushed') }
    }
    const head = action === 'generate' && review.historyHead === undefined
      ? undefined : await readCommitHead(client, cwd)
    if (!current()) throw new Error('The selected checkout changed.')
    const headBefore = await verifyCommitBaseline(client, cwd, review, head)
    if (!current()) throw new Error('The selected checkout changed.')
    if (include && reviewed.unstaged.length) {
      if (!workingPatch)
        throw new Error('Could not verify unstaged changes. Reopen the dialog or commit staged changes only.')
      await verifyReviewedPatch(client, cwd, workingPatch, true, true)
      if (!current()) throw new Error('The selected checkout changed.')
    }
    const next = await panel(context)
    if (!current() || !matchesCommitScope(reviewed, next, include))
      throw new Error('The checkout changed after review. Reopen the dialog before committing.')
    if (action === 'generate') {
      const subject = await generateSubject(client, cwd, task, include, current, locale)
      return { subject }
    }
    const push = action === 'both'
    if (push && !samePushTarget(reviewed, next))
      throw new Error('The push target changed. Review the branch and remote.')
    if (!current()) throw new Error('The selected checkout changed.')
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
    )
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'commit', cwd, message: message.trim(), include_unstaged: include, push },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'ack')
      throw new Error('The daemon did not confirm the commit.')
    if (!clearCommitIntent(storage, key, receipt))
      throw new Error('Commit confirmed. Another pending commit needs review.')
    return { notice: desktopText(locale, push ? 'commit.committed_and_pushed' : 'commit.committed') }
  } finally {
    visit.stop()
    if (task && action !== 'generate') invalidateTaskWorkspace(client, task.id)
  }
}

// Mirrors ProviderKind::display_name and commit_generation_model in waku-protocol.
// The daemon chooses the actual generation model even when the task has a different one.
export function generationLabel(task: Pick<AgentSession, 'provider' | 'model'>) {
  const names: Record<AgentSession['provider'], string> = {
    antigravity: 'Antigravity CLI',
    amp: 'Amp',
    claude: 'Claude Code',
    codex: 'Codex CLI',
    copilot: 'GitHub Copilot',
    cursor: 'Cursor CLI',
    deepSeek: 'DeepSeek Harness',
    devin: 'Devin CLI',
    droid: 'Droid',
    fx: 'Fx',
    openCode: 'OpenCode',
    goose: 'Goose',
    grok: 'Grok Build',
    kimi: 'Kimi Code',
    muse: 'Muse Code',
    ohMyPi: 'Oh My Pi',
    pi: 'Pi',
  }
  const model =
    task.provider === 'codex'
      ? 'GPT-5.6-Luna'
      : task.provider === 'claude'
        ? 'Claude Haiku 4.5'
        : task.model
  return [names[task.provider], model].filter(Boolean).join(' · ')
}
