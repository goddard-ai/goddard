import type { AgentSession, WakuClient } from '@waku/client'
import { cachedBossProject, managedProject } from './managed-chats'
import { openPanelDocument, type PanelTabs } from './panel-tabs'
import type { GitFileTarget } from './git-file-content'

export function bossFilesRoot(workspace: string) {
  const path = workspace.replace(/[\\/]+$/, '')
  if (!/^(?:\/|[A-Za-z]:[\\/]|\\\\)/.test(path) || path.includes('\0')) return
  const separator = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
  if (separator < 0 || /^(?:\.|\.\.)$/.test(path.slice(separator + 1))) return
  return path.slice(0, separator + 1) + 'files'
}

export function bossFiles(client: WakuClient, identity: string, scope: string) {
  const project = cachedBossProject(client, identity)
  const cwd = project && bossFilesRoot(project.path)
  if (!cwd) return
  return {
    cwd,
    owner: JSON.stringify([scope, cwd]),
    editor: { daemon: scope, cwd, taskId: scope, privateTask: true },
  }
}

// A restored selection can arrive before the private project has been opened.
export async function restoreBossFiles(
  client: WakuClient,
  task: AgentSession,
  identity: string,
  current: () => boolean,
) {
  if (identity !== task.project_id || !current()) return false
  const project = await managedProject(client, task, current, 'boss')
  return !!(current() && project && project.id === identity && bossFilesRoot(project.path))
}

export function openBossFile(state: PanelTabs, scope: string, owner: string, target: GitFileTarget) {
  // The three pinned Boss tabs always precede document tabs.
  return openPanelDocument(state, scope, owner, target, false)
}
