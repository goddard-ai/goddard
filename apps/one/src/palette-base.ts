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
  const workspace = task && eligibleWorktree(task)
  if (!workspace || !task || !client?.connected) return null
  const cwd = workspace.path
  const base = workspace.baseBranch ?? null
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
  return {
    base,
    client,
    id: JSON.stringify([checkout, task.id, base]),
    load: () => baseChoices(client, cwd, base),
    async choose(branch: string, destination: string) {
      if (!current()) return
      if (destination === base) return notify('Already based on ' + base)
      const finish = available() && beginGitOperation(checkout)
      if (!finish) return notify('Another Git operation needs attention.')
      const panel = gitPanelFor(checkout)
      panel?.changing(true)
      notify('Rebasing onto ' + destination + '…')
      try {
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
    },
  }
}
