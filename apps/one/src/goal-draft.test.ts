import { expect, test } from 'bun:test'
import type { AgentSession, SlashCommand, WakuClient } from '@waku/client'
import type { CompactTarget } from './compact-context'
import { submitGoal, dispatchGoal, saveObjective, type GoalEditor } from './goal-command'
import { prepareGoalTask } from './goal-draft'
import { newSideChat, sideChatTab, sideDraftGoal } from './side-chat'
import { newTask } from './new-task'

const builtin: SlashCommand = {
  name: 'goal',
  scope: 'Builtin',
  template: null,
  description: '',
  argument_hint: null,
}
function fixture(parent?: AgentSession) {
  const task = newTask('project')
  const state = { saved: null as AgentSession | null, fail: false, active: true }
  const calls: any[] = []
  const created: AgentSession[] = []
  const editors: GoalEditor[] = []
  const client = {
    connected: true,
    async request(command: any, id?: string, runtime?: string) {
      calls.push({ command, id, runtime })
      switch (command.type) {
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: task.project_id, path: '/repo' }],
            sessions: [...(parent ? [parent] : []), ...(state.saved ? [state.saved] : [])],
          }
        case 'workspace':
          return {
            type: 'workspace',
            result: { type: 'worktreeCreated', worktree: { name: 'wt', path: '/wt' } },
          }
        case 'saveTaskState':
          if (state.fail) throw new Error('lost connection')
          state.saved = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [state.saved] }
        case 'hydrateSession':
          return { type: 'session', session: state.saved }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: null }
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'probeProvider':
          return { type: 'providerProbe', probe: { installed: true, path: '/bin/codex' } }
        case 'start':
          return { type: 'started' }
        case 'promptWithConfiguration':
        case 'goal':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const target: CompactTarget = {
    task,
    client,
    cwd: '/repo',
    draft: true,
    current: () => state.active,
    notify: () => {},
    observe: async () => {},
    draftGoal: {
      current: () => state.active,
      created: (s) => created.push(s),
      retainWorkspace: (workspace) => {
        task.workspace = workspace
      },
    },
  }
  const submit = (text: string) =>
    submitGoal(
      target,
      text,
      () => true,
      (editor) => editors.push(editor),
      builtin,
    )
  return { submit, editors, task, state, calls, target, created }
}

test('goal-first editor creates nothing until confirmed and saves a system notice without a user turn', async () => {
  const { submit, editors, calls, created, task } = fixture()
  await submit('/goal')
  expect(calls).toHaveLength(0)
  const objective = 'finish one two three four five six seven'
  await dispatchGoal(editors[0]!, saveObjective(null, objective, false))
  expect(created[0]?.auto_title).toBe('finish one two three four five six')
  expect(created[0]?.turns).toHaveLength(0)
  expect(created[0]?.messages).toMatchObject([
    {
      role: 'system',
      turn_id: null,
      content: 'Set goal: ' + objective,
      notice: { type: 'status', kind: 'goal' },
    },
  ])
  expect(calls.at(-1)).toMatchObject({
    id: task.id,
    runtime: calls.find((entry) => entry.command.type === 'start').runtime,
    command: { type: 'goal', operation: { objective, replace: false, status: 'active' } },
  })
})
test('goal notice truncates by code point and respects a human title', () => {
  const task = { ...newTask('p'), title: 'Mine' }
  const result = prepareGoalTask(task, '🌱'.repeat(121))
  expect(result.messages[0]?.content).toBe('Set goal: ' + '🌱'.repeat(119) + '…')
  expect(result.auto_title).toBeNull()
  expect(task.messages).toHaveLength(0)
})
test('failed saves retain a new worktree and retry without creating another', async () => {
  const { task, state, submit, calls, target } = fixture()
  task.workspace = { kind: 'newWorktree', baseBranch: 'dev' }
  target.draftGoal!.worktreeOptions = { syncDefault: true, syncBranches: ['dev', 'test'] }
  state.fail = true
  await expect(submit('/goal test')).rejects.toThrow('lost connection')
  expect(calls.find((call) => call.command.type === 'workspace').command.operation).toMatchObject({
    sync_default_branch: true, sync_branches: ['dev', 'test'],
  })
  expect(task.workspace).toMatchObject({ kind: 'worktree', path: '/wt', baseBranch: 'dev' })
  expect(calls.some((c) => c.command.type === 'goal')).toBe(false)
  state.fail = false
  target.cwd = '/wt'
  await submit('/goal test')
  expect(calls.filter((c) => c.command.type === 'workspace')).toHaveLength(1)
  const start = calls.find((entry) => entry.command.type === 'start')
  expect(start.command.options.cwd).toBe('/wt')
  expect(start.runtime).toBeTruthy()
  expect(calls.at(-1).runtime).toBe(start.runtime)
  expect(calls.at(-1).command.type).toBe('goal')
})
test('an existing task after an ambiguous save is opened without replaying the command', async () => {
  const { task, state, submit, calls, created } = fixture()
  state.saved = prepareGoalTask(task, 'earlier')
  await expect(submit('/goal new')).rejects.toThrow('already saved')
  expect(created).toEqual([state.saved])
  expect(calls.map((c) => c.command.type)).toEqual(['loadTaskState'])
})
test('pause or clear on an empty draft never materializes a task', async () => {
  const { submit, calls } = fixture()
  for (const action of ['pause', 'resume', 'clear'])
    await expect(submit('/goal ' + action)).rejects.toThrow('Set a goal first')
  expect(calls).toHaveLength(0)
})

test('managed goal-first tasks record one notice then start a hidden prompt on the new runtime', async () => {
  const { submit, task, calls, state } = fixture()
  task.provider = 'claude'
  await submit('/goal finish review')
  expect(state.saved?.thread_goal).toMatchObject({
    objective: 'finish review',
    managedSinceMessage: 1,
    status: 'active',
  })
  expect(state.saved?.thread_goal?.managedId).toBeTruthy()
  expect(state.saved?.messages).toHaveLength(1)
  expect(calls.at(-1)).toMatchObject({
    runtime: calls.find((c) => c.command.type === 'start').runtime,
    id: task.id,
    command: { type: 'promptWithConfiguration', hidden: true },
  })
  expect(calls.at(-1).command.prompt).toContain('Start working toward this goal.')
})

test('goal-first side chats start on the child and refuse an archived parent', async () => {
  const parent = newTask('project')
  const { target, submit, calls, state } = fixture(parent)
  const child = newSideChat(parent)
  const tab = sideChatTab('task', 'host', parent, child, 'Side chat')
  tab.initial = child
  target.task = child
  let refreshed = 0
  target.draftGoal = sideDraftGoal(tab, () => true, () => refreshed++)
  parent.archived_at = 1
  await expect(submit('/goal review')).rejects.toThrow('parent task changed')
  expect(state.saved).toBeNull()
  parent.archived_at = null
  await submit('/goal review')
  expect(refreshed).toBe(1)
  expect(state.saved).toMatchObject({
    id: child.id, side_chat_of: parent.id, messages: [{ content: 'Set goal: review' }],
  })
  expect(calls.at(-1)).toMatchObject({ id: child.id, command: { type: 'goal' } })
  expect(target.draftGoal?.current()).toBe(false)
})
