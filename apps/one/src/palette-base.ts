import type { AgentSession, WakuClient } from '@waku/client'
import { eligibleWorktree, baseChoices } from './git-base'
import { beginGitOperation, pendingGitOperation, gitPanelFor } from './git-operation'
import { runGitSync } from './git-sync'

export type BaseCommand = NonNullable<ReturnType<typeof baseCommand>>
export function baseCommand(
  task: AgentSession | null,
  client: WakuClient | null,
  daemon: string,
  current: () => boolean,
  notify: (message: string) => void,
  refresh: (conflict: boolean) => void,
) {
  const workspace = task && eligibleWorktree(task, true)
  if (!workspace || !task || !client?.connected) return null
  const cwd = workspace.path
  const base = workspace.baseBranch ?? null
  const canChange = !!eligibleWorktree(task)
  if (!canChange && !base) return null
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
  async function rebase(destination: string, reviewedBranch?: string) {
    if (!current() || !client || !task) return
    const finish = available() && beginGitOperation(checkout)
    if (!finish) return notify('Another Git operation needs attention.')
    const panel = gitPanelFor(checkout)
    panel?.changing(true)
    notify('Rebasing onto ' + destination + '…')
    try {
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
        notify(error instanceof Error ? error.message : 'Could not change base.')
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
    id: JSON.stringify([checkout, task.id, base]),
    load: () => baseChoices(client, cwd, base),
    rebaseCurrent: () => (base ? rebase(base) : undefined),
    choose(branch: string, destination: string) {
      if (!current() || !canChange) return
      if (destination === base) return notify('Already based on ' + base)
      return rebase(destination, branch)
    },
  }
}
