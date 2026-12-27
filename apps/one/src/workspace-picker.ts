import { trackDraftCheckout } from './draft-worktree-cleanup'
import { pendingGitOperation } from './git-operation'
import { changeComposerBranch, type BranchChoice } from './branch-choice'
import type {
  AgentSession,
  BranchSnapshot,
  RepoWorktree,
  SessionWorkspace,
  WakuClient,
} from '@waku/client'
import { createDraftWorktree } from './draft-workspace'
import { canMoveTaskToWorktree, copyCheckoutForWorktree } from './move-task-worktree'

export type WorkspacePreferences = {
  defaultWorkspace?: 'local' | 'last_used' | 'new_worktree'
  defaultBase?: boolean
  accent: boolean
  syncDefault: boolean
  syncBranches: string[]
}
export const workspaceDefaults: WorkspacePreferences = {
  accent: true,
  syncDefault: false,
  syncBranches: [],
}

export type WorkspaceChoice =
  | BranchChoice
  | { kind: 'local' }
  | { kind: 'planned'; base?: string | null }
  | { kind: 'existing'; path: string; name: string; branch: string | null }
  | { kind: 'create'; base: string | null; name: string | null }
  | { kind: 'move'; name: string | null }

// Remember the mode, never the path of a materialized checkout.
export function workspacePreference(choice: WorkspaceChoice, next: SessionWorkspace) {
  if (choice.kind === 'create') return { kind: 'newWorktree' } as const
  if (choice.kind === 'branch' && choice.mode === 'reset')
    return { kind: 'newWorktree', baseBranch: choice.name.trim() } as const
  return next
}

export type WorkspacePickerTarget = {
  preferences: WorkspacePreferences
  path: string
  draft: boolean
  disabled: boolean
  choose: (choice: WorkspaceChoice, preferences: WorkspacePreferences) => Promise<void>
}

export function workspaceBases(
  workspace: AgentSession['workspace'],
  snapshot: BranchSnapshot | null,
) {
  const current = snapshot?.current ?? snapshot?.detached_head ?? 'HEAD'
  const bases: Array<string | null> = [current]
  const fallback = snapshot?.default_branch ?? null
  if (fallback !== current) bases.push(fallback)
  if (
    workspace?.kind === 'newWorktree' &&
    workspace.baseBranch &&
    !bases.includes(workspace.baseBranch)
  )
    bases.push(workspace.baseBranch)
  return bases
}

export function existingWorktreeName(path: string) {
  const parts = path.split(/[\\/]/).filter(Boolean)
  const leaf = parts.at(-1)
  return (parts.at(-4) === 'worktrees' && parts.at(-3) === leaf ? parts.at(-2) : leaf) ?? path
}

export function existingWorktrees(
  entries: readonly RepoWorktree[],
  projectPath: string,
  query: string,
) {
  const filter = query.trim().toLowerCase()
  return entries.flatMap((entry) => {
    if (entry.isMain || entry.path === projectPath) return []
    const name = existingWorktreeName(entry.path)
    if (
      filter &&
      ![entry.path, entry.branch].some((value) => value?.toLowerCase().includes(filter))
    )
      return []
    return [{ kind: 'existing' as const, path: entry.path, name, branch: entry.branch ?? null }]
  })
}

export async function listExistingWorktrees(client: WakuClient, cwd: string) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'listWorktrees', cwd, skip_status: true },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'repoWorktrees' ||
    !response.result.entries
  )
    throw new Error('Could not load worktrees. Go back and try again.')
  return response.result.entries
}

export async function chooseDraftWorkspace(
  client: WakuClient,
  task: AgentSession,
  projectPath: string,
  choice: WorkspaceChoice,
  preferences: WorkspacePreferences,
  current: () => boolean,
  daemon = 'local',
  remoteScope?: string,
): Promise<SessionWorkspace> {
  const check = () => {
    if (!current() || !client.connected) throw new Error('The draft or its checkout changed.')
  }
  check()
  if (choice.kind === 'branch')
    return changeComposerBranch(
      client,
      task,
      projectPath,
      daemon,
      choice,
      true,
      current,
      remoteScope,
    )
  if (choice.kind === 'planned')
    return {
      kind: 'newWorktree',
      baseBranch: preferences.defaultBase ? null : (choice.base ?? null),
    }
  if (choice.kind === 'local') return { kind: 'local' }
  if (choice.kind === 'existing') {
    const entries = await listExistingWorktrees(client, projectPath)
    check()
    const entry = existingWorktrees(entries, projectPath, '').find(
      (item) => item.path === choice.path,
    )
    if (pendingGitOperation(JSON.stringify([daemon, choice.path])))
      throw new Error('The worktree is busy. Select it again.')
    if (!entry || entry.branch !== choice.branch)
      throw new Error('The worktree changed. Select it again.')
    if (task.workspace?.kind === 'worktree' && task.workspace.path === entry.path)
      return task.workspace
    return {
      kind: 'worktree',
      name: entry.name,
      path: entry.path,
      branch: entry.branch,
      baseBranch: null,
      borrowed: true,
    }
  }
  if (choice.kind === 'move') {
    if (!canMoveTaskToWorktree(task)) throw new Error('This task cannot move to a worktree.')
    const copy = await copyCheckoutForWorktree(client, projectPath, choice.name)
    return { kind: 'worktree', name: copy.name, path: copy.path }
  }
  const created = await createDraftWorktree(
    client,
    { ...task, workspace: { kind: 'newWorktree', baseBranch: choice.base } },
    projectPath,
    check,
    { ...preferences, name: choice.name },
  )
  if (created.workspace?.kind !== 'worktree') throw new Error('The worktree is unavailable.')
  // Capture HEAD before the draft can open a terminal or editor in this checkout.
  await trackDraftCheckout(client, task, projectPath, created.workspace)
  return created.workspace
}
