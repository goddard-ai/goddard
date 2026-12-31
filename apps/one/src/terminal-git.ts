import type { WakuClient } from '@waku/client'
import { gitRoot } from './git-file-content'
import { gitPanelFor, pendingGitOperation } from './git-operation'

export type TerminalGitRoot = {
  client: WakuClient
  scope: string
  root: string
  current: () => boolean
}

// Resolve on the terminal's daemon, including for SSH. A reconnect can
// replace the worktree behind an unchanged pane and shell directory.
export function watchTerminalGitRoot(
  client: WakuClient,
  scope: string,
  directory: string,
  publish: (value: TerminalGitRoot | null) => void,
) {
  let generation = 0
  const stop = client.subscribeConnectionState((state) => {
    const visit = ++generation
    publish(null)
    if (state !== 'connected') return
    const current = () => visit === generation && client.connected
    void gitRoot(client, directory)
      .then((root) => {
        if (current()) publish({ client, scope, root, current })
      })
      .catch(() => {
        // A failed lookup cannot authorize operations against another task.
      })
  })
  return () => {
    generation++
    stop()
  }
}

// Older terminal commands journaled the shell directory. Finish recovery
// there before starting new work at the shared repository root.
export function terminalGitDirectory(
  storage: Pick<Storage, 'getItem'>,
  daemon: string,
  directory: string,
  root: string,
) {
  if (directory === root) return root
  const nested = JSON.stringify([daemon, directory])
  const checkout = JSON.stringify([daemon, root])
  const pending = (key: string) =>
    storage.getItem('goddard.one.pending-commit:' + key) !== null ||
    storage.getItem('goddard.one.pending-sync:' + key) !== null ||
    storage.getItem('goddard.one.legacy-landing:' + key) !== null
  if (pendingGitOperation(nested)) return null
  if (!pending(nested)) return root
  if (pendingGitOperation(checkout) || gitPanelFor(checkout) || pending(checkout)) return null
  return directory
}
