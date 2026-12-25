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
  if (!item.resume || item.exited || item.detached || item.command || item.commandTerminal) return null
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

export async function restoredDirectory(client: WakuClient, saved: string, root: string) {
  if (saved === root) return root
  try {
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'browseDirectory', path: saved },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'directory')
      throw new Error('Could not check the saved terminal directory.')
    return saved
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
        return root
    }
    throw error
  }
}
