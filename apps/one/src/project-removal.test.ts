import { expect, test } from 'bun:test'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { removeCatalogProject, withoutRemovedProject, type RemovalTarget } from './project-removal'
import {
  forgetRemoteProjectDrafts,
  peekRemoteDraftState,
  saveRemoteDraftState,
} from './remote-draft-state'

function fixture(path = '/repo') {
  const sent: Command[] = []
  const catalog = {
    type: 'taskState',
    projectlessRoot: '/scratch',
    projects: [
      { id: 'p', path },
      { id: 'other', path: '/other' },
    ],
    sessions: [
      { id: 'nested', project_id: 'other', side_chat_of: 'child' },
      { id: 'child', project_id: 'other', side_chat_of: 'parent' },
      { id: 'parent', project_id: 'p' },
      { id: 'keep', project_id: 'other' },
    ],
  }
  const target: RemovalTarget = {
    cwd: path,
    projectId: '["host","p"]',
    current: () => true,
    remote: { hostId: 'host', identity: {}, projectId: 'p' },
    client: {
      request: async (command: Command) => {
        sent.push(command)
        return command.type === 'loadTaskState' ? catalog : { type: 'ack' }
      },
    } as unknown as WakuClient,
  }
  return { target, catalog, sent }
}

test('removal uses the original daemon UUID and follows side chats across project rows', async () => {
  const { target, catalog, sent } = fixture()
  const result = await removeCatalogProject(target, (ids) => expect(ids.has('nested')).toBe(true))
  expect(sent).toEqual([{ type: 'loadTaskState' }, { type: 'removeProject', projectId: 'p' }])
  expect(result.ids).toEqual(new Set(['parent', 'child', 'nested']))
  const next = withoutRemovedProject(
    catalog as unknown as Parameters<typeof withoutRemovedProject>[0],
    result.projectId,
  )
  expect(next.projects.map((p) => p.id)).toEqual(['other'])
  expect(next.sessions.map((t) => t.id)).toEqual(['keep'])
  expect(catalog.sessions).toHaveLength(4)
})

test('stale clients, moved folders, projectless workspaces and active forks block removal', async () => {
  for (const reason of ['client', 'moved', 'projectless', 'legacy', 'fork']) {
    const { target, catalog, sent } = fixture(
      reason === 'projectless' ? '/scratch/session' : '/repo',
    )
    if (reason === 'legacy') {
      catalog.projectlessRoot = '/home/host/.goddard/projects'
      catalog.projects[0]!.path = target.cwd = '/home/host/.waku/2024-01-01/task'
    }
    if (reason === 'client') target.current = () => sent.length === 0
    if (reason === 'moved') catalog.projects[0]!.path = '/moved'
    await expect(
      removeCatalogProject(target, (ids) => {
        if (reason === 'fork' && ids.has('child')) throw new Error('fork pending')
      }),
    ).rejects.toThrow()
    expect(sent).toEqual([{ type: 'loadTaskState' }])
  }
})

test('an unexpected daemon response cannot authorize cleanup', async () => {
  const { target, catalog } = fixture()
  target.client = { request: async () => catalog } as unknown as WakuClient
  await expect(removeCatalogProject(target, () => {})).rejects.toThrow('did not confirm')
})

test('remote draft cleanup includes private drafts and isolates other host identities', () => {
  const host = {},
    other = {}
  for (const identity of [host, other]) {
    for (const id of ['p', 'private', 'keep']) {
      saveRemoteDraftState(identity, id, {
        id,
        project_id: id === 'keep' ? 'q' : 'p',
      } as AgentSession)
    }
  }
  forgetRemoteProjectDrafts(host, 'p')
  expect(peekRemoteDraftState(host, 'p')).toBeUndefined()
  expect(peekRemoteDraftState(host, 'private')).toBeUndefined()
  expect(peekRemoteDraftState(host, 'keep')?.project_id).toBe('q')
  expect(peekRemoteDraftState(other, 'private')?.project_id).toBe('p')
})
