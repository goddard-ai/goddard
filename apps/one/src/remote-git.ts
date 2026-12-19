import type { AgentSession } from '@waku/client'

export function remoteGitTarget(
  hostId: string,
  task: Pick<AgentSession, 'project_id' | 'workspace'>,
  projects: readonly { id: string; path: string }[],
) {
  const project = projects.find((item) => item.id === task.project_id)
  const workspace = task.workspace
  if (!project || workspace?.kind === 'newWorktree') return null
  const worktree = workspace?.kind === 'worktree' ? workspace : null
  if (worktree?.adoptedBy) return null
  const cwd = worktree ? worktree.path : project.path
  if (!cwd) return null
  return {
    cwd,
    base: worktree?.baseBranch ?? null,
    daemon: JSON.stringify(['remote', hostId, project.id]),
  }
}

export function remoteCheckoutCurrent(
  target: NonNullable<ReturnType<typeof remoteGitTarget>>,
  live: ReturnType<typeof remoteGitTarget>,
) {
  return (
    !!live && live.daemon === target.daemon && live.cwd === target.cwd && live.base === target.base
  )
}
