import { desktopText, type DesktopLocale } from './desktop-language'
import { beginFollowUpPush, clearLandingFollowUp, matchesFollowUp, type LandingFollowUp } from './landing-follow-up'
import type { AgentSession, WakuClient } from '@waku/client'
import { readCommitHead } from './git-commit-journal'
import { pushReviewedBranch } from './git-push'
import { pushLandedBase, type BasePushJournal } from './landed-push-action'

// The caller owns the checkout operation lock and watches for reconnects.
export async function pushWorkspaceBranch(
  client: WakuClient,
  task: AgentSession,
  cwd: string,
  current: () => boolean,
  expected?: LandingFollowUp,
  locale: DesktopLocale = 'en',
  journal?: BasePushJournal,
) {
  const active = () => client.connected && current()
  if (!active() || task.archived_at != null || task.workspace?.kind === 'newWorktree') return
  if (expected && !matchesFollowUp(task, expected)) return
  if (task.workspace?.kind !== 'worktree') {
    // An upstream is absent for detached HEAD. Uncommitted edits do not block a push.
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    if (!active()) return
    if (response.type !== 'workspace' || response.result.type !== 'gitPanel')
      throw new Error('Could not inspect the current branch.')
    const reviewed = response.result.snapshot
    const upstream = reviewed?.upstream
    if (!reviewed?.can_push || !upstream || upstream.behind !== 0 || !(upstream.ahead > 0)) return
    const historyHead = reviewed.head ? undefined : await readCommitHead(client, cwd)
    if (!active()) return
    await pushReviewedBranch(client, cwd, null, { reviewed, historyHead }, active, 'shortcut')
    return 'Push completed.'
  }

  if (task.workspace.path !== cwd || task.workspace.adoptedBy) return
  // A compact catalog row can omit the landed notice. Never infer the base from
  // a partial transcript when the last landing may name a different branch.
  const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
  if (!active()) return
  const live = response.type === 'session' ? response.session : null
  if (
    !live ||
    live.id !== task.id ||
    (expected && !matchesFollowUp(live, expected)) ||
    live.project_id !== task.project_id ||
    live.detail_loaded === false ||
    live.archived_at != null ||
    live.workspace?.kind !== 'worktree' ||
    live.workspace.adoptedBy ||
    live.workspace.path !== cwd ||
    live.workspace.baseBranch !== task.workspace.baseBranch
  )
    throw new Error('The task checkout changed. Review the selected task.')
  const notice = live.messages.findLast((message) => message.notice?.type === 'landed')?.notice
  // A fresh landing can precede its transcript receipt. The suggestion owns
  // the exact base returned by the daemon, even when a prior notice differs.
  const base = expected?.base ?? (notice?.type === 'landed' ? notice.base : live.workspace.baseBranch)
  if (!base) return desktopText(locale, 'push_base.no_base')
  const status = await client.request({
    type: 'workspace',
    operation: { type: 'basePushState', cwd, base },
  })
  if (!active()) return
  if (status.type !== 'workspace' || status.result.type !== 'basePushState')
    throw new Error('Could not load base branch status.')
  const { upstream, ahead } = status.result.state
  if (!upstream) {
    if (expected) clearLandingFollowUp(client, task.id)
    return desktopText(locale, 'push_base.no_upstream', { base })
  }
  if (ahead === 0) {
    beginFollowUpPush(client, cwd, base)?.(true)
    return desktopText(locale, 'push_base.up_to_date', { base, upstream })
  }
  const pushed = await pushLandedBase(client, cwd, base, upstream, active, undefined, journal)
  return pushed
    ? desktopText(locale, 'push_base.pushed', { base, upstream })
    : desktopText(locale, 'push_base.up_to_date', { base, upstream })
}
