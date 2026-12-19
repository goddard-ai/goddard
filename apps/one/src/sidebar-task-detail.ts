import type { AgentSession } from '@waku/client'

export type SidebarTaskDetail = {
  label: string
  icon: 'folder' | 'branch' | 'server' | 'chat' | 'user'
  worktree: boolean
}

/** Match the desktop's single-line preview of an unselected task's unsent text. */
export function sidebarDraftPreview(text: string | undefined, selected: boolean, enabled: boolean) {
  if (!enabled || selected || !text) return ''
  return text.trim().split(/\s+/u).join(' ')
}

/** Match the desktop's project-or-workspace detail for ordinary task rows. */
export function sidebarTaskDetail(
  task: Pick<AgentSession, 'workspace' | 'friend_peer_name' | 'friend_peer_id'>,
  project: { name: string; projectless: boolean; branch?: string | null } | null,
  groupedByProject: boolean,
  remote?: { name: string; status: string | null; showHost?: boolean },
): SidebarTaskDetail | null {
  const workspace = task.workspace
  const worktree = workspace?.kind === 'worktree'
  let label =
    task.friend_peer_name ??
    (groupedByProject
      ? workspace?.kind === 'worktree'
        ? workspace.name
        : workspace?.kind === 'newWorktree'
          ? workspace.baseBranch
          : (project?.branch ?? null)
      : project?.projectless
        ? 'Chat'
        : (project?.name ?? 'Unknown Project'))
  if (remote?.showHost)
    label = [label, remote.name, remote.status === 'Password required' ? remote.status : null]
      .filter(Boolean)
      .join(' · ')
  if (!label) return null
  return {
    label,
    icon: task.friend_peer_id
      ? 'user'
      : groupedByProject
        ? 'branch'
        : remote?.showHost
          ? 'server'
          : project?.projectless
            ? 'chat'
            : 'folder',
    worktree,
  }
}
