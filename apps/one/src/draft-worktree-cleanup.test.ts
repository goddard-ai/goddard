import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { cleanupDraftCheckout, trackDraftCheckout } from './draft-worktree-cleanup'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import { remoteDraftsForHost, saveRemoteDraftState } from './remote-draft-state'
import { newTask } from './new-task'
import { fileEditors, editorKey } from './git-file-editors'

const path = '/dev/worktrees/repo/blue/repo'
const key = JSON.stringify(['local', path])
function fixture() {
  const checkout = {
    kind: 'worktree' as const,
    path: path + '/',
    name: 'blue',
    borrowed: false,
    adoptedBy: null as string | null,
  }
  const draft = { ...newTask('project'), workspace: checkout }
  const drafts: AgentSession[] = []
  const projects = [{ id: 'project', path: '/dev/repo' }]
  const sessions: AgentSession[] = []
  const state = {
    held: false,
    current: true,
    head: 'abc',
    branch: '',
    dirty: 0 as number | null,
    main: false,
    journal: false,
    lost: false,
  }
  const removals: unknown[] = []
  let disconnect = () => {}
  let afterRead = () => {}
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      disconnect = () => {
        listener('disconnected')
        listener('connected')
      }
      return () => {}
    },
    async request(request: { type: string; operation?: { type: string; skip_status?: boolean } }) {
      if (request.type === 'loadTaskState') {
        afterRead()
        return { type: 'taskState', projects, sessions }
      }
      const op = request.operation
      if (op?.type === 'listWorktrees') {
        return {
          type: 'workspace',
          result: {
            type: 'repoWorktrees',
            entries: [
              {
                path,
                head: state.head,
                isMain: state.main,
                branch: state.branch,
                dirtyFiles: state.dirty,
              },
            ],
          },
        }
      }
      if (op?.type === 'removeWorktree') {
        removals.push(op)
        if (state.lost) throw new Error('reply lost')
        return { type: 'workspace', result: { type: 'ack' } }
      }
      throw new Error('Unexpected RPC')
    },
  } as unknown as WakuClient
  const guard = {
    current: () => state.current,
    held: () => state.held,
    drafts: (): Iterable<AgentSession> => drafts,
    projectPath: projects[0]!.path,
    git: {
      daemon: 'local',
      rewindScope: 'desktop',
      storage: { getItem: () => (state.journal ? 'busy' : null) },
    },
  }
  trackDraftCheckout(client, draft, guard.projectPath, checkout)
  return {
    client,
    guard,
    draft,
    state,
    drafts,
    sessions,
    projects,
    removals,
    disconnect: () => disconnect(),
    afterRead: (callback: () => void) => {
      afterRead = callback
    },
    cleanup: () => cleanupDraftCheckout(client, draft, guard),
  }
}

test('only the original draft creation record can release a detached checkout, once and without force', async () => {
  const f = fixture()
  expect(
    await cleanupDraftCheckout(
      f.client,
      { ...f.draft, workspace: { ...f.draft.workspace } },
      f.guard,
    ),
  ).toBe(false)
  expect(await cleanupDraftCheckout(f.client, { ...f.draft, id: 'other' }, f.guard)).toBe(false)
  expect(await cleanupDraftCheckout(fixture().client, f.draft, f.guard)).toBe(false)
  const pending = f.cleanup()
  expect(pendingGitOperation(key)).toBeDefined()
  expect(await pending).toBe(true)
  expect(await f.cleanup()).toBe(false)
  expect(f.removals).toEqual([{ type: 'removeWorktree', path: path + '/', force: false }])
  expect(pendingGitOperation(key)).toBeUndefined()
})

test('borrowed, adopted, moved, dirty, committed, switched and unverifiable checkouts survive', async () => {
  for (const change of [
    { dirty: 1 },
    { dirty: null },
    { head: 'other' },
    { branch: 'feature' },
    { main: true },
    { journal: true },
    { held: true },
    { current: false },
  ]) {
    const f = fixture()
    Object.assign(f.state, change)
    expect(await f.cleanup()).toBe(false)
    expect(f.removals).toHaveLength(0)
  }
  for (const change of [{ borrowed: true }, { adoptedBy: 'next' }, { path: '/other' }]) {
    const f = fixture()
    Object.assign(f.draft.workspace, change)
    expect(await f.cleanup()).toBe(false)
    expect(f.removals).toHaveLength(0)
  }
})

test('recheck catalog, remote siblings, terminal and connection ownership immediately before removal', async () => {
  for (const change of [
    'session',
    'nested',
    'draft',
    'remote',
    'moved',
    'terminal',
    'connection',
    'submitted',
  ]) {
    const f = fixture()
    const other = { ...f.draft, id: 'other' }
    const identity = {}
    if (change === 'remote') f.guard.drafts = () => remoteDraftsForHost(identity)
    f.afterRead(() => {
      switch (change) {
        case 'session':
          f.sessions.push(other)
          break
        case 'nested':
          f.projects.push({ id: 'other', path: path + '/nested' })
          break
        case 'draft':
          f.drafts.push(other)
          break
        case 'remote':
          saveRemoteDraftState(identity, 'other', other)
          break
        case 'moved':
          f.projects[0]!.path = '/moved'
          break
        case 'terminal':
          f.state.held = true
          break
        case 'connection':
          f.disconnect()
          break
        case 'submitted':
          f.sessions.push(f.draft)
          break
      }
    })
    expect(await f.cleanup()).toBe(false)
    expect(f.removals).toHaveLength(0)
  }
})

test('Git locks and live editors protect the checkout and lost removal replies never retry', async () => {
  const release = beginGitOperation(key)!
  try {
    expect(await fixture().cleanup()).toBe(false)
  } finally {
    release()
  }
  const f = fixture()
  const scope = { daemon: 'local', taskId: f.draft.id, cwd: path + '/nested', privateTask: false }
  const target = { path: 'notes', source: 'worktree' as const }
  const editor = fileEditors.acquire(f.client, scope, target)
  const unsubscribe = editor.subscribe(() => {})
  try {
    expect(await f.cleanup()).toBe(false)
  } finally {
    unsubscribe()
    fileEditors.release(editorKey(scope, target), editor)
  }
  const lost = fixture()
  lost.state.lost = true
  expect(await lost.cleanup()).toBe(false)
  expect(await lost.cleanup()).toBe(false)
  expect(lost.removals).toHaveLength(1)
  expect(pendingGitOperation(key)).toBeUndefined()
})
