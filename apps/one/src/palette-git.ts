import { pushReviewedBranch } from './git-push'
import type { AgentSession, WakuClient } from '@waku/client'
import { eligibleWorktree, baseChoices } from './git-base'
import { beginGitOperation, pendingGitOperation, gitPanelFor } from './git-operation'
import { runGitSync } from './git-sync'

export type PaletteGit = NonNullable<ReturnType<typeof paletteGit>>
export function paletteGit(
  task: AgentSession | null,
  client: WakuClient | null,
  daemon: string,
  projectPath: string | null,
  current: () => boolean,
  notify: (message: string) => void,
  refresh: (conflict: boolean) => void,
) {
  if (
    !task ||
    !client?.connected ||
    task.archived_at != null ||
    task.workspace?.kind === 'newWorktree'
  )
    return null
  const workspace = eligibleWorktree(task, true)
  const cwd = task.workspace?.kind === 'worktree' ? workspace?.path : projectPath
  if (!cwd) return null
  const base = workspace?.baseBranch ?? null
  const canChange = !!eligibleWorktree(task)
  const checkout = JSON.stringify([daemon, cwd])
  const key = 'goddard.one.pending-sync:' + checkout
  function available() {
    try {
      return (
        !pendingGitOperation(checkout) &&
        (gitPanelFor(checkout)?.available() ?? true) &&
        [
          key,
          'goddard.one.pending-commit:' + checkout,
          'goddard.one.legacy-landing:' + checkout,
        ].every((key) => localStorage.getItem(key) === null)
      )
    } catch {
      return false
    }
  }
  if (!available()) return null
  async function execute(
    action: 'push' | 'pull' | 'pull-rebase' | { destination: string; reviewedBranch?: string },
  ) {
    if (!current() || !client?.connected || !task || !cwd) return
    const finish = available() && beginGitOperation(checkout)
    if (!finish) return notify('Another Git operation needs attention.')
    const panel = gitPanelFor(checkout)
    panel?.changing(true)
    if (typeof action !== 'string') notify('Rebasing onto ' + action.destination + '…')
    if (action === 'pull') notify('Pulling changes…')
    try {
      if (typeof action === 'string') {
        const result = await runPaletteGit(client, cwd, base, action, localStorage, key, current)
        if (current()) {
          notify(result ?? 'Conflict during rebase')
          refresh(!result)
        }
        return
      }
      const { destination, reviewedBranch } = action
      let branch = reviewedBranch
      if (!branch) {
        const identity = await client.request({
          type: 'workspace',
          operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
        })
        if (
          identity.type !== 'workspace' ||
          identity.result.type !== 'branchMetadata' ||
          !identity.result.snapshot?.current
        )
          throw new Error('Check out a branch before rebasing.')
        branch = identity.result.snapshot.current
      }
      const result = await runGitSync(
        client,
        cwd,
        base,
        { kind: 'base', target: { branch, destination, original: base, taskId: task.id } },
        localStorage,
        key,
        current,
      )
      if (current()) {
        if (result) notify(result)
        else notify('Conflict rebasing onto ' + destination)
        refresh(!result)
      }
    } catch (error) {
      if (current()) {
        notify(error instanceof Error ? error.message : 'Could not complete the Git operation.')
        refresh(localStorage.getItem(key) !== null)
      }
    } finally {
      finish()
      panel?.changing(false)
    }
  }
  return {
    base,
    client,
    canChange,
    cwd,
    run: (action: GitAction) => execute(action),
    id: JSON.stringify([checkout, task.id, base]),
    load: () => baseChoices(client, cwd, base),
    rebaseCurrent: () => (base ? execute({ destination: base }) : undefined),
    choose(branch: string, destination: string) {
      if (!current() || !canChange) return
      if (destination === base) return notify('Already based on ' + base)
      return execute({ destination, reviewedBranch: branch })
    },
  }
}

type GitAction = 'push' | 'pull' | 'pull-rebase'
export const gitCommands = [
  ['push', 'Git: Push', 'git push publish upstream remote'],
  ['pull', 'Git: Pull', 'git pull fetch fast forward upstream remote'],
  ['pull-rebase', 'Git: Pull with Rebase', 'git pull fetch rebase sync upstream remote'],
] as const

export async function runPaletteGit(
  client: WakuClient,
  cwd: string,
  base: string | null,
  action: GitAction,
  storage: Storage,
  key: string,
  current: () => boolean,
) {
  const active = () => client.connected && current() && storage.getItem(key) === null
  if (!active()) throw new Error('The selected checkout or pending sync changed.')
  if (action === 'pull') {
    // The daemon checks cleanliness and divergence when handling the fast-forward request.
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'pullUpstream', cwd, strategy: 'merge', fast_forward_only: true },
    })
    if (
      response.type !== 'workspace' ||
      response.result.type !== 'pull' ||
      response.result.outcome !== 'clean'
    )
      throw new Error('Could not confirm the fast-forward pull. Check the checkout.')
    return 'Changes pulled'
  }
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  const snapshot =
    response.type === 'workspace' && response.result.type === 'gitPanel'
      ? response.result.snapshot
      : null
  if (!snapshot || !active()) throw new Error('Could not confirm the selected checkout.')
  if (action === 'push') {
    await pushReviewedBranch(client, cwd, base, snapshot, active)
    return 'Push completed.'
  }
  if (!snapshot.upstream) throw new Error('This branch has no upstream.')
  return runGitSync(client, cwd, base, { kind: 'sync', reviewed: snapshot }, storage, key, current)
}
