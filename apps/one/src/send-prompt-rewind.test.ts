import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { sendPrompt } from './send-prompt'

const replacement = { turnId: 'replacement-turn', messageId: 'replacement-message' }

function fixture(
  changeAt: number | null,
  change: (task: AgentSession) => AgentSession = (task) => ({
    ...task,
    turns: [...task.turns, { id: 'other', turn_count: 2 } as AgentSession['turns'][number]],
  }),
) {
  const selected = {
    id: 'task',
    project_id: 'project',
    provider: 'codex',
    runtime_mode: 'full-access',
    status: 'idle',
    history_generation: 4,
    metadata_revision: 2,
    workspace: { kind: 'worktree', path: '/work' },
    turns: [{ id: 'retained', turn_count: 1, status: 'completed' }],
    messages: [],
  } as unknown as AgentSession
  const calls: string[] = []
  const requests: Array<{ type: string }> = []
  let hydrations = 0
  const client = {
    request: async (command: { type: string }) => {
      calls.push(command.type)
      requests.push(command)
      if (command.type === 'hydrateSession') {
        hydrations++
        return {
          type: 'session',
          session: hydrations === changeAt ? change(selected) : selected,
        }
      }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      if (command.type === 'rewindReplacementPrompt') return { type: 'ack' }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  return { client, selected, calls, requests }
}

test('a replacement is withheld when task history changes at any send handoff', async () => {
  for (const changeAt of [1, 2, 3]) {
    const item = fixture(changeAt)
    await expect(
      sendPrompt(
        item.client,
        item.selected,
        'edited',
        async () => {},
        undefined,
        undefined,
        [],
        true,
        replacement,
      ),
    ).rejects.toThrow('task changed after the rewind')
    expect(item.calls).not.toContain('rewindReplacementPrompt')
    if (changeAt === 1) expect(item.calls).not.toContain('workspace')
  }
})

test('a stale composer cannot send into a changed project or checkout', async () => {
  const changes: Array<(task: AgentSession) => AgentSession> = [
    (task) => ({ ...task, project_id: 'another-project' }),
    (task) => ({ ...task, workspace: { kind: 'local' } }),
    (task) => ({ ...task, workspace: { kind: 'worktree', path: '/other', name: 'other' } }),
    (task) => ({ ...task, workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'another' } }),
    (task) => ({ ...task, incognito: true }),
  ]
  for (const change of changes) {
    const item = fixture(1, change)
    await expect(sendPrompt(item.client, item.selected, 'queued from the old checkout', async () => {}))
      .rejects.toThrow('task workspace changed')
    expect(item.calls).toEqual(['hydrateSession'])
  }
})

test('a replacement refuses changed checkout, cursor, settings or generation', async () => {
  const changes: Array<(task: AgentSession) => AgentSession> = [
    (task) => ({ ...task, history_generation: 5 }),
    (task) => ({ ...task, metadata_revision: 3 }),
    (task) => ({ ...task, workspace: { ...task.workspace!, kind: 'worktree', path: '/other' } }),
    (task) => ({ ...task, provider_cursor: { provider: 'codex', threadId: 'different' } }),
    (task) => ({ ...task, model: 'another-model' }),
  ]
  for (const change of changes) {
    const item = fixture(2, change)
    await expect(
      sendPrompt(
        item.client,
        item.selected,
        'edited',
        async () => {},
        undefined,
        undefined,
        [],
        true,
        replacement,
      ),
    ).rejects.toThrow('task changed after the rewind')
    expect(item.calls).not.toContain('rewindReplacementPrompt')
  }
})

test('a replacement continues when its reviewed history stays current', async () => {
  const item = fixture(null)
  await sendPrompt(
    item.client,
    item.selected,
    'edited',
    async () => {},
    undefined,
    undefined,
    [],
    true,
    replacement,
  )
  expect(item.calls.filter((type) => type === 'hydrateSession')).toHaveLength(3)
  expect(item.calls.at(-1)).toBe('rewindReplacementPrompt')
  expect(item.requests.at(-1)).toMatchObject({
    historyGeneration: 4,
    metadataRevision: 2,
    expectedTurns: ['retained'],
    projectId: 'project',
    workspace: { kind: 'worktree', path: '/work' },
    cwd: '/work',
    prompt: 'edited',
    turnId: replacement.turnId,
    messageId: replacement.messageId,
  })
})

test('replacement send stops if its task ownership changes during preflight', async () => {
  const item = fixture(null)
  await expect(
    sendPrompt(
      item.client,
      item.selected,
      'edited',
      async () => {},
      undefined,
      undefined,
      [],
      true,
      replacement,
      undefined,
      () => {
        if (item.calls.includes('attachSession')) throw new Error('selected task changed')
      },
    ),
  ).rejects.toThrow('selected task changed')
  expect(item.calls).not.toContain('rewindReplacementPrompt')
})
