import { expect, test } from 'bun:test'
import type { AgentSession, ThreadGoal, WakuClient, SlashCommand } from '@waku/client'
import type { CompactTarget } from './compact-context'
import { newTask } from './new-task'
import {
  dispatchGoal,
  pauseNativeGoalForDecision,
  goalAction,
  goalUsage,
  saveObjective,
  submitGoal,
  type GoalEditor,
} from './goal-command'

const goal: ThreadGoal = {
  status: 'paused',
  objective: 'finish tests',
  tokensUsed: 1200,
  timeUsedSeconds: 92460,
  tokenBudget: 1000000,
}
const builtin: SlashCommand = {
  name: 'goal',
  scope: 'Builtin',
  template: null,
  argument_hint: null,
  description: '',
}

function fixture() {
  const task = { ...newTask('project'), thread_goal: goal }
  const state = { active: true, session: task as AgentSession, ignoreSave: false }
  const calls: any[] = []
  const editors: GoalEditor[] = []
  const client = {
    connected: true,
    async request(command: any, id?: string, runtime?: string) {
      calls.push({ command, id, runtime })
      switch (command.type) {
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'workspace':
          return { type: 'workspace', result: { type: 'slashCommands', commands: [builtin] } }
        case 'hydrateSession':
          return { type: 'session', session: state.session }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'owner' }
        case 'saveTaskState':
          if (!state.ignoreSave) state.session = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [state.session] }
        case 'promptWithConfiguration':
        case 'goal':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const target: CompactTarget = {
    client,
    task,
    cwd: '/repo',
    draft: false,
    current: () => state.active,
    observe: async () => {},
    notify: () => {},
  }
  const submit = (text: string, picked?: SlashCommand) =>
    submitGoal(
      target,
      text,
      () => true,
      (editor) => editors.push(editor),
      picked,
    )
  return { target, submit, editors, calls, state }
}
test('editing preserves resumable status, finished goals restart and replacement requires confirmation', () => {
  expect(goalAction('edit', goal)).toEqual({ objective: goal.objective, replace: false })
  expect(saveObjective(goal, '  edit ', false)).toEqual({
    kind: 'set',
    objective: 'edit',
    status: 'paused',
    replace: false,
  })
  for (const status of ['active', 'paused', 'blocked', 'usageLimited'] as const)
    expect(goalAction('new', { ...goal, status })).toEqual({ objective: 'new', replace: true })
  for (const status of ['complete', 'budgetLimited'] as const)
    expect(goalAction('new', { ...goal, status })).toEqual({
      kind: 'set',
      objective: 'new',
      status: 'active',
      replace: true,
    })
  expect(goalAction('new', null)).toMatchObject({ replace: false, status: 'active' })
  expect(() => saveObjective(goal, ' ', false)).toThrow()
  expect(goalUsage(goal)).toBe('1d 1h 41m · 1.2k / 1.0M tokens')
})
test('typed controls target only the attached provider runtime', async () => {
  for (const [text, operation] of [
    ['pause', { kind: 'set', status: 'paused', objective: null, replace: false }],
    ['resume', { kind: 'set', status: 'active', objective: null, replace: false }],
    ['clear', { kind: 'clear' }],
  ] as const) {
    const { submit, calls, target } = fixture()
    expect(await submit('/goal ' + text)).toBe(true)
    expect(calls.at(-1)).toEqual({
      command: { type: 'goal', operation },
      id: target.task.id,
      runtime: 'owner',
    })
  }
})
test('stale replacement and disconnected host never overwrite another goal', async () => {
  const { submit, editors, state, calls } = fixture()
  await submit('/goal another task')
  const editor = editors[0]!
  expect(editor.replace).toBe(true)
  state.session = { ...state.session, thread_goal: { ...goal, objective: 'changed' } }
  await expect(dispatchGoal(editor, saveObjective(goal, editor.objective, true))).rejects.toThrow(
    'goal changed',
  )
  state.active = false
  await expect(dispatchGoal(editor, { kind: 'clear' })).rejects.toThrow('task changed')
  expect(calls.some((c) => c.command.type === 'goal')).toBe(false)
})
test('overrides fall through, managed goals stay off native transport and picker opens the editor', async () => {
  const { submit, editors, state, calls } = fixture()
  for (const scope of ['Project', 'User'] as const)
    expect(await submit('/goal clear', { ...builtin, scope })).toBe(false)
  expect(calls).toHaveLength(0)
  await submit('/goal ', builtin)
  expect(editors[0]?.objective).toBe(goal.objective)
  state.session = { ...state.session, thread_goal: { ...goal, managedId: 'managed' } }
  expect(await submit('/goal clear')).toBe(true)
  expect(state.session.thread_goal).toBeNull()
  expect(calls.some((c) => c.command.type === 'goal')).toBe(false)
})

test('managed edits preserve pause, rotate identity and resume with a hidden reminder', async () => {
  const { submit, editors, state, calls } = fixture()
  state.session.thread_goal = { ...goal, managedId: 'original' }
  await submit('/goal edit')
  const editor = editors[0]!
  expect(editor.managed).toBe(true)
  await dispatchGoal(editor, saveObjective(editor.goal, 'revised', false))
  expect(state.session.thread_goal).toMatchObject({
    objective: 'revised',
    status: 'paused',
    managedSinceMessage: 0,
  })
  expect(state.session.thread_goal?.managedId).not.toBe('original')
  expect(calls.some((c) => c.command.type === 'attachSession')).toBe(false)
  await submit('/goal resume')
  expect(calls.at(-1).command).toMatchObject({ type: 'promptWithConfiguration', hidden: true })
  expect(calls.at(-1).command.prompt).toContain('Build on the work already done')
  await submit('/goal pause')
  expect(state.session.thread_goal?.status).toBe('paused')
  expect(calls.filter((c) => c.command.type === 'promptWithConfiguration')).toHaveLength(1)
})

test('changing a busy goal removes its parked reminder while keeping human text', async () => {
  const { submit, state, calls } = fixture()
  state.session.thread_goal = { ...goal, managedId: 'original' }
  state.session.status = 'working'
  await submit('/goal resume')
  const reminder = state.session.queued_messages![0]!
  expect(reminder.hidden).toBe(true)
  expect(calls.some((c) => c.command.type === 'attachSession')).toBe(false)
  const human = { ...reminder, id: 'user', hidden: false, durable: true }
  state.session.queued_messages!.push(human)
  await submit('/goal pause')
  expect(state.session.queued_messages).toEqual([human])
})

test('an acknowledged clear that did not persist reports a conflict', async () => {
  const { submit, state } = fixture()
  state.session.thread_goal = { ...goal, managedId: 'original' }
  state.ignoreSave = true
  await expect(submit('/goal clear')).rejects.toThrow('not cleared')
})

test('a decision pauses only the still-current native goal after runtime attachment', async () => {
  for (const change of [
    'none',
    'queue',
    'new-turn',
    'goal',
    'rewind',
    'busy',
    'offline',
    'managed',
  ]) {
    const { target, state, calls } = fixture()
    const task = {
      ...target.task,
      thread_goal: { ...goal, status: 'active' as const },
      turns: [{ id: 'turn', status: 'completed' } as AgentSession['turns'][number]],
    }
    state.session = task
    const changed = await pauseNativeGoalForDecision(
      target.client,
      task,
      target.current,
      async () => {
        if (change === 'queue')
          state.session = { ...task, queued_messages: [{ id: 'queued' } as any] }
        if (change === 'new-turn')
          state.session = { ...task, turns: [{ ...task.turns[0]!, id: 'replacement' }] }
        if (change === 'goal')
          state.session = { ...task, thread_goal: { ...task.thread_goal, objective: 'different' } }
        if (change === 'rewind') state.session = { ...task, history_generation: 1 }
        if (change === 'busy') state.session = { ...task, status: 'working' }
        if (change === 'offline') state.active = false
        if (change === 'managed')
          state.session = { ...task, thread_goal: { ...task.thread_goal, managedId: 'managed' } }
      },
    )
    expect(changed).toBe(change === 'none')
    expect(calls.filter((c) => c.command.type === 'goal')).toEqual(
      change === 'none'
        ? [
            {
              id: task.id,
              runtime: 'owner',
              command: {
                type: 'goal',
                operation: { kind: 'set', objective: null, status: 'paused', replace: false },
              },
            },
          ]
        : [],
    )
  }
})
