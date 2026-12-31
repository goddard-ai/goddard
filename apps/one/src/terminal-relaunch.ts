import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { WakuRpcError, type WakuClient } from '@waku/client'
import type { AgentSession, Project } from '@waku/client'
import type { DesktopTerminal } from './terminal-layout'
import type { PaneTree } from './terminal-panes'

// A saved shell can be recreated only while its original task still owns
// this exact workspace. Reattachment itself never needs to spawn a process.
export function relaunchTerminal(
  item: DesktopTerminal,
  sessions: readonly AgentSession[],
  projects: readonly Pick<Project, 'id' | 'path'>[],
): DesktopTerminal | null {
  if (!item.resume || item.exited || item.detached || item.command || item.commandTerminal)
    return null
  if (item.owner) {
    const owner = sessions.find((task) => task.id === item.owner)
    if (!owner || owner.archived_at != null || owner.incognito || owner.friend_peer_id) return null
    const workspace = owner.workspace
    const root =
      workspace?.kind === 'worktree'
        ? workspace.adoptedBy
          ? null
          : workspace.path
        : workspace?.kind === 'newWorktree'
          ? null
          : projects.find((project) => project.id === owner.project_id)?.path
    if (!root || root !== item.cwd) return null
  }
  const directory = item.shell.workingDirectory || item.cwd
  // OpenTerminal replaces any existing PTY with its ID. Never reuse the
  // stored ID for a new shell, even after the daemon reports it missing.
  return {
    ...item,
    id: crypto.randomUUID(),
    bridgeOwner: undefined,
    scrollbackId: item.scrollbackId ?? item.id,
    resume: false,
    launchDirectory: directory,
    error: null,
    shell: { workingDirectory: directory, running: false, lastExit: null },
  }
}

export function replacePaneId(tree: PaneTree, oldId: string, id: string): PaneTree {
  if (typeof tree === 'string') return tree === oldId ? id : tree
  return {
    ...tree,
    first: replacePaneId(tree.first, oldId, id),
    second: replacePaneId(tree.second, oldId, id),
  }
}

async function directoryExists(client: WakuClient, saved: string) {
  try {
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'browseDirectory', path: saved },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'directory')
      throw new Error('Could not check the saved terminal directory.')
    return true
  } catch (error) {
    // BrowseDirectory reports a context chain instead of a typed filesystem error.
    // A permission or service failure must not silently change the shell's cwd.
    if (error instanceof WakuRpcError && client.connected) {
      const message = error.message
      if (
        message === 'Directory not found' ||
        message === `not a directory: ${saved}` ||
        (message.startsWith(`could not open directory ${saved}: `) &&
          /\(os error (?:2|20)\)$/.test(message))
      )
        return false
    }
    throw error
  }
}

export async function restoredDirectory(
  client: WakuClient,
  saved: string,
  root: string,
  current = () => true,
  workspaceBound = false,
) {
  // The workspace can be archived independently of the saved shell directory.
  // Never open a replacement PTY until its anchor exists on the daemon host.
  if (workspaceBound || saved === root) {
    if (!(await directoryExists(client, root)) || !current()) return null
    if (saved === root) return root
    return (await directoryExists(client, saved)) ? saved : root
  }
  // Standalone terminals may have navigated away from their original directory.
  if (await directoryExists(client, saved)) return saved
  return current() && (await directoryExists(client, root)) ? root : null
}

// Only plain shells can be recreated. Returning no handler lets TerminalSession
// mark a missing command exited without probing a possibly inaccessible cwd.
export function missingShellHandler(
  client: WakuClient,
  pane: Pick<DesktopTerminal, 'command' | 'commandTerminal'>,
  saved: string,
  root: string,
  events: {
    workspace?: { owner: string; signal: AbortSignal }
    current: () => boolean
    restore: (directory: string) => void
    error: (message: string) => void
  },
) {
  if (pane.command || pane.commandTerminal) return undefined
  return async () => {
    const { workspace } = events
    const current = () => !workspace?.signal.aborted && events.current()
    if (!current()) return
    let interrupted = false
    let stopped = false
    let checking = false
    let changed = false
    let unwatch: (() => void) | undefined
    const disconnect = client.subscribeConnectionState((state) => {
      if (state === 'connected') return
      interrupted = true
      if (unwatch && !checking) stop()
    })
    function stop() {
      if (stopped) return
      stopped = true
      disconnect()
      unwatch?.()
      workspace?.signal.removeEventListener('abort', stop)
    }
    async function check() {
      if (stopped) return
      if (checking) {
        changed = true
        return
      }
      checking = true
      try {
        do {
          changed = false
          if (!current()) return stop()
          if (interrupted || !client.connected) break
          const directory = await restoredDirectory(
            client,
            saved,
            root,
            () => current() && !interrupted,
            !!workspace,
          )
          if (!current()) return stop()
          if (interrupted || !client.connected) break
          if (directory === null) {
            if (changed) continue
            // Like the Rust panel, wait silently for checkout restoration.
            // A standalone terminal has no task to signal a later retry.
            if (!workspace) {
              events.error('Could not restore the terminal directory.')
              stop()
            }
            return
          }
          events.restore(directory)
          stop()
          return
        } while (changed)
        events.error('Connection changed while restoring the terminal directory.')
        stop()
      } catch {
        stop()
        if (current()) events.error('Could not restore the terminal directory.')
      } finally {
        checking = false
      }
    }
    if (workspace) {
      workspace.signal.addEventListener('abort', stop, { once: true })
      unwatch = subscribeWorkspaceInvalidation(client, workspace.owner, () => void check())
    }
    await check()
  }
}
