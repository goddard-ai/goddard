import { expect, test } from 'bun:test'
import type { ProviderSessionSummary, WakuClient } from '@waku/client'
import { importProviderSession, providerSessionKey } from './provider-session-import'

const summary: ProviderSessionSummary = {
  cursor: { provider: 'claude', sessionId: 'native' },
  title: 'Saved conversation', cwd: '/missing', cwd_missing: true, created_at: 1, updated_at: 2,
}

test('import preserves the native cursor and uses the daemon-resolved checkout', async () => {
  const requests: object[] = []
  const client = {
    connected: true,
    async request(command: { type: string; sessions?: object[] }) {
      requests.push(command)
      if (command.type === 'loadTaskState') return { type: 'taskState', projects: [], sessions: [] }
      if (command.type === 'loadProviderSession') return {
        type: 'providerSessionHistory', resolvedCwd: '/repo',
        history: { turns: [], messages: [{ id: 'message', content: 'Saved text' }] },
      }
      return { type: 'taskStateSaved', sessions: command.sessions }
    },
  } as unknown as WakuClient
  const { task, project } = await importProviderSession(client, summary, () => true)
  expect(task.provider_cursor).toEqual(summary.cursor)
  expect(project?.path).toBe('/repo')
  expect(task.messages[0]?.content).toBe('Saved text')
  expect(requests.at(-1)).toMatchObject({
    type: 'saveTaskState', projects: [{ path: '/repo' }], sessions: [{ project_id: project!.id }],
  })
})

test('an imported native session is reused despite a different resume offset', async () => {
  const cursor = { provider: 'claude', sessionId: 'native', resumeAt: 'message' } as const
  const client = {
    connected: true,
    async request(command: { type: string }) {
      expect(command.type).toBe('loadTaskState')
      return { type: 'taskState', sessions: [{ id: 'existing', provider_cursor: cursor }] }
    },
  } as unknown as WakuClient
  expect(providerSessionKey(cursor)).toBe(providerSessionKey(summary.cursor))
  expect((await importProviderSession(client, summary, () => true)).task.id).toBe('existing')
})

test('replacing the source while history loads prevents writes to its catalog', async () => {
  const requests: string[] = []
  let current = true
  const client = {
    connected: true,
    async request(command: { type: string }) {
      requests.push(command.type)
      if (command.type === 'loadTaskState') return { type: 'taskState', sessions: [] }
      current = false
      return { type: 'providerSessionHistory', resolvedCwd: '/repo', history: { turns: [], messages: [] } }
    },
  } as unknown as WakuClient

  await expect(importProviderSession(client, summary, () => current)).rejects.toThrow('no longer active')
  expect(requests).toEqual(['loadTaskState', 'loadProviderSession'])
})
