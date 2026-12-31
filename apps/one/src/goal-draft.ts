import { recordOperation } from './action-journal'
import { taskEnvironment, reconcileSavedSession, setTitleFromPrompt, type AgentSession } from '@waku/client'
import type { CompactTarget } from './compact-context'
import { createDraftWorktree } from './draft-workspace'

export type GoalDraftOwner = {
  resolveEnvironment?: () => Promise<AgentSession>
  worktreeOptions?: import('./draft-workspace').WorktreeOptions
  current: () => boolean
  created: (task: AgentSession) => void
  retainWorkspace: (workspace: AgentSession['workspace']) => void
}

export function prepareGoalTask(draft: AgentSession, objective: string): AgentSession {
  if (draft.turns.length || draft.messages.length || draft.thread_goal || !objective.trim())
    throw new Error('Open the saved task before setting a goal.')
  return recordGoalNotice(draft, objective)
}

export function recordGoalNotice(draft: AgentSession, objective: string): AgentSession {
  const now = Math.floor(Date.now() / 1000)
  const task = { ...draft, updated_at: now }
  setTitleFromPrompt(task, objective)
  const chars = Array.from(objective)
  const notice = chars.length > 120 ? chars.slice(0, 119).join('').trimEnd() + '…' : objective
  return {
    ...task,
    messages: [
      ...draft.messages,
      {
        id: crypto.randomUUID(),
        turn_id: null,
        role: 'system',
        content: 'Set goal: ' + notice,
        notice: { type: 'status', kind: 'goal' },
        created_at: now,
        streaming: false,
      },
    ],
  }
}

export async function activateGoalDraft(
  target: CompactTarget,
  objective: string,
): Promise<CompactTarget> {
  const { client, task, cwd, draftGoal } = target
  if (!draftGoal) throw new Error('The draft is unavailable.')
  function check() {
    if (!client.connected || !target.current() || !draftGoal?.current())
      throw new Error('The selected draft changed.')
  }
  check()
  const resolved = draftGoal.resolveEnvironment ? await draftGoal.resolveEnvironment() : task
  check()
  const prepared = prepareGoalTask(resolved, objective)
  const catalog = await client.request({ type: 'loadTaskState' })
  check()
  if (
    catalog.type !== 'taskState' ||
    !catalog.projects.some(
      (p) => p.id === task.project_id && (task.workspace?.kind === 'worktree' || p.path === cwd),
    )
  )
    throw new Error('The draft project changed.')
  if (task.side_chat_of) {
    const parent = catalog.sessions.find((s) => s.id === task.side_chat_of)
    if (
      !parent ||
      parent.archived_at != null ||
      parent.side_chat_of ||
      parent.project_id !== task.project_id ||
      !!parent.incognito !== !!task.incognito
    )
      throw new Error('The parent task changed.')
  }
  const existing = catalog.sessions.find((s) => s.id === task.id)
  if (existing) {
    if (existing.project_id === task.project_id) draftGoal.created(existing)
    throw new Error('The task was already saved. Check its goal before continuing.')
  }
  const ready = await createDraftWorktree(client, prepared, cwd, check, draftGoal.worktreeOptions)
  let saved: AgentSession
  try {
    check()
    const response = await client.request({
      type: 'saveTaskState',
      projects: [],
      liveSessionIds: [ready.id],
      sessions: [ready],
      sessionTails: [],
    })
    const row =
      response.type === 'taskStateSaved' &&
      response.sessions.find((s) => s.id === ready.id && s.project_id === ready.project_id)
    if (!row) throw new Error('The daemon did not save the goal task.')
    saved = reconcileSavedSession(ready, row)
  } catch (cause) {
    if (task.workspace?.kind === 'newWorktree' && ready.workspace?.kind === 'worktree')
      draftGoal.retainWorkspace(ready.workspace)
    throw cause
  }
  if (!task.incognito) recordOperation(client, saved, 'new-task')
  draftGoal.created(saved)
  if (taskEnvironment(saved) !== taskEnvironment(ready))
    throw new Error('The saved environment changed. Reopen the task.')
  if (
    ready.workspace?.kind === 'worktree' &&
    (saved.workspace?.kind !== 'worktree' || saved.workspace.path !== ready.workspace.path)
  )
    throw new Error('The saved workspace changed. Reopen the task.')
  return {
    ...target,
    task: saved,
    draft: false,
    draftGoal: undefined,
    cwd: ready.workspace?.kind === 'worktree' ? ready.workspace.path : cwd,
  }
}
