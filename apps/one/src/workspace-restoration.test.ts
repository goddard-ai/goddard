import { restoreDormantWorkspace } from './restore-dormant-workspace'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { undoTaskArchive } from './task-archive'
import type { WorkspaceContext } from './workspace-restoration'

function fixture(projectless = false) {
  const state = {
    task: {
      id: 't',
      project_id: 'p',
      metadata_revision: 8,
      archived_at: 123,
      workspace: projectless
        ? { kind: 'local' }
        : { kind: 'worktree', path: '/host/wt', name: 'wt', branch: 'feature' },
    } as AgentSession,
    archive: true,
    created: true,
    branch: null as string | null,
    turns: [1, 7, 4],
    fail: '',
    current: true,
    rejectEdit: false,
    onArchive: () => {},
  }
  const calls: string[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          sessions: [state.task],
          projects: [{ id: 'p', path: projectless ? '/host/chats/task' : '/host/project' }],
          projectlessRoot: '/host/chats',
        }
      if (command.type === 'workspace') {
        const op = command.operation
        calls.push(op.type)
        if (op.type === state.fail) return { type: 'workspace', result: { type: 'ack' } }
        const result = () => {
          switch (op.type) {
            case 'restoreProjectlessWorkspace':
              expect(op.path).toBe('/host/chats/task')
              return { type: 'bool', value: state.created }
            case 'deleteRef':
              expect(op).toEqual({
                type: 'deleteRef',
                cwd: '/host/project',
                git_ref: 'refs/waku/session-t-archive',
              })
              expect(state.task.workspace).toMatchObject({ branch: state.branch })
              return { type: 'ack' }
            case 'hasRef':
              expect(op).toEqual({
                type: 'hasRef',
                cwd: '/host/project',
                git_ref: 'refs/waku/session-t-archive',
              })
              return { type: 'bool', value: state.archive }
            case 'sessionTurnRefs':
              expect(op.session_id).toBe('t')
              return { type: 'turnRefs', turn_counts: state.turns }
            case 'ensureWorktree':
              expect(op).toEqual({
                type: 'ensureWorktree',
                project_path: '/host/project',
                path: '/host/wt',
                branch: 'feature',
                base_ref: state.archive
                  ? 'refs/waku/session-t-archive'
                  : state.turns.length
                    ? 'refs/waku/session-t-turn-7'
                    : null,
              })
              return { type: 'worktreeEnsured', created: state.created, branch: state.branch }
            default:
              throw new Error(op.type)
          }
        }
        return { type: 'workspace', result: result() }
      }
      expect(command.type).toBe('applySidebarIntent')
      const { edit, expected_revision } = command.intent
      calls.push(edit.edit.type)
      if (edit.edit.type === 'archive') state.onArchive()
      expect(expected_revision).toBe(state.task.metadata_revision)
      if (edit.edit.type === 'placement' && state.fail === 'placement')
        return { type: 'sidebarIntent', result: { type: 'task', session: state.task } }
      if (state.rejectEdit)
        return { type: 'sidebarIntent', result: { type: 'blocked', reason: 'changed elsewhere' } }
      state.task = {
        ...state.task,
        metadata_revision: expected_revision + 1,
        ...(edit.edit.type === 'workspace'
          ? { workspace: edit.edit.workspace }
          : edit.edit.type === 'placement'
            ? { dormant_at: edit.edit.dormant_at }
            : { archived_at: edit.edit.archived_at }),
      }
      return { type: 'sidebarIntent', result: { type: 'task', session: state.task } }
    },
  } as unknown as WakuClient
  let generation = 0
  const context: WorkspaceContext = {
    client,
    clientId: 'c',
    generation: () => ++generation,
    current: () => state.current,
  }
  return { state, calls, context, restore: () => undoTaskArchive(context, state.task) }
}

test('restore a zipped or already-present chat on the owning daemon before unarchiving', async () => {
  for (const created of [true, false]) {
    const { state, calls, restore } = fixture(true)
    state.created = created
    expect((await restore()).archived_at).toBeNull()
    expect(calls).toEqual(['restoreProjectlessWorkspace', 'archive'])
  }
})
test('restored detached branch is persisted before archive state using the new revision', async () => {
  const { calls, restore } = fixture()
  const result = await restore()
  expect(result.workspace).toMatchObject({ branch: null })
  expect(result.metadata_revision).toBe(10)
  expect(calls).toEqual(['hasRef', 'ensureWorktree', 'workspace', 'archive', 'deleteRef'])
})
test('without an archive use the highest checkpoint, then the daemon default when none exist', async () => {
  for (const turns of [[1, 7, 4], []]) {
    const { state, calls, restore } = fixture()
    state.archive = false
    state.turns = turns
    state.branch = 'feature'
    await restore()
    expect(calls).toEqual(['hasRef', 'sessionTurnRefs', 'ensureWorktree', 'archive'])
  }
})
test('an existing worktree keeps its branch and needs no workspace edit', async () => {
  const { state, calls, restore } = fixture()
  state.created = false
  expect((await restore()).workspace).toMatchObject({ branch: 'feature' })
  expect(calls).toEqual(['hasRef', 'ensureWorktree', 'archive'])
})
test('failed restore or rejected branch metadata never marks the task active', async () => {
  for (const fail of [
    'hasRef',
    'sessionTurnRefs',
    'ensureWorktree',
    'restoreProjectlessWorkspace',
    'workspace',
  ]) {
    const { state, calls, restore } = fixture(fail === 'restoreProjectlessWorkspace')
    state.fail = fail
    state.rejectEdit = fail === 'workspace'
    state.archive = fail !== 'sessionTurnRefs'
    await expect(restore()).rejects.toThrow()
    expect(calls).not.toContain('archive')
    expect(calls).not.toContain('deleteRef')
  }
})
test('refuse an adopted worktree before requesting any filesystem operation', async () => {
  const { state, calls, restore } = fixture()
  if (state.task.workspace?.kind === 'worktree') state.task.workspace.adoptedBy = 'other'
  await expect(restore()).rejects.toThrow('another task')
  expect(calls).toEqual([])
})

test('restore keeps the snapshot until activation succeeds and refreshes the recreated checkout', async () => {
  const { context, state, restore, calls } = fixture()
  const checkout = JSON.stringify(['local', '/host/wt'])
  const seen: string[] = []
  subscribeWorkspaceInvalidation(context.client, 'shared', () => seen.push('shared'), '/host/wt')
  subscribeWorkspaceInvalidation(context.client, 'other', () => seen.push('other'), '/host/other')
  state.onArchive = () => {
    expect(pendingGitOperation(checkout)).toBeDefined()
    throw new Error('lost archive reply')
  }
  await expect(restore()).rejects.toThrow('lost archive reply')
  expect(calls).not.toContain('deleteRef')
  expect(seen).toEqual(['shared'])
  expect(pendingGitOperation(checkout)).toBeUndefined()
})

test('a competing Git operation blocks restore on its own daemon only', async () => {
  const { context, restore, calls } = fixture()
  const daemon = JSON.stringify(['remote', 'host', 'p'])
  context.daemon = daemon
  const release = beginGitOperation(JSON.stringify([daemon, '/host/wt']))!
  try {
    await expect(restore()).rejects.toThrow('Git operation')
    expect(calls).toEqual([])
    context.daemon = 'local'
    expect((await restore()).archived_at).toBeNull()
  } finally {
    release()
  }
})

test('waking a swept checkout consumes its snapshot only after confirmed placement', async () => {
  for (const confirmed of [false, true]) {
    const { context, state, calls } = fixture()
    state.task = { ...state.task, archived_at: null, dormant_at: 12, updated_at: 12 }
    if (!confirmed) state.fail = 'placement'
    const wake = restoreDormantWorkspace(context, state.task, null)
    if (confirmed) await wake
    else await expect(wake).rejects.toThrow('restored task placement')
    expect(calls).toEqual([
      'hasRef', 'ensureWorktree', 'workspace', 'placement', ...(confirmed ? ['deleteRef'] : []),
    ])
    expect(pendingGitOperation('["local","/host/wt"]')).toBeUndefined()
  }
})
