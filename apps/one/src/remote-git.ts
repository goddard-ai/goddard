import type { AgentSession } from '@waku/client'

export function remoteGitTarget(
  hostId: string,
  task: Pick<AgentSession, 'project_id' | 'workspace' | 'incognito'>,
  projects: readonly { id: string; path: string }[],
) {
  const project = projects.find((item) => item.id === task.project_id)
  const workspace = task.workspace
  if (!project?.path || workspace?.kind === 'newWorktree') return null
  const worktree = workspace?.kind === 'worktree' ? workspace : null
  if (worktree?.adoptedBy) return null
  const cwd = worktree ? worktree.path : project.path
  if (!cwd) return null
  return {
    // Keep recovery journals tied to the checkout, but invalidate an open
    // review if its parent project moves or the task changes workspace kind.
    projectPath: project.path,
    linked: !!worktree,
    branch: worktree?.branch ?? null,
    borrowed: !!worktree?.borrowed,
    incognito: !!task.incognito,
    cwd,
    base: worktree?.baseBranch ?? null,
    daemon: JSON.stringify(['remote', hostId, project.id]),
  }
}

export function remoteCheckoutCurrent(
  target: NonNullable<ReturnType<typeof remoteGitTarget>>,
  live: ReturnType<typeof remoteGitTarget>,
  expectedBase?: string,
) {
  return (
    !!live &&
    live.daemon === target.daemon &&
    live.projectPath === target.projectPath &&
    live.linked === target.linked &&
    live.branch === target.branch &&
    live.borrowed === target.borrowed &&
    live.incognito === target.incognito &&
    live.cwd === target.cwd &&
    (live.base === target.base || (target.linked && live.base === expectedBase))
  )
}

export function remoteGitPanelKey(
  target: NonNullable<ReturnType<typeof remoteGitTarget>>,
  taskId: string,
) {
  return JSON.stringify([
    target.daemon,
    taskId,
    target.projectPath,
    target.linked,
    target.branch,
    target.borrowed,
    target.cwd,
    target.base,
    target.incognito,
  ])
}
