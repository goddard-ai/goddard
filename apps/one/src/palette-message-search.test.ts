import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { parseSessionMessageSearch } from '@waku/client/session-search'
import { paletteSearchJobs, searchPaletteMessages } from './palette-message-search'

test('palette routes visible and hidden tasks by host and rejects out-of-scope hits', async () => {
  const calls: string[] = []
  function client(host: string) {
    return {
      connected: true,
      async request(command: { sessionIds: string[] }) {
        calls.push(host + ':' + command.sessionIds.join(','))
        if (host === 'failed') throw new Error('gone')
        return {
          type: 'sessionMessageMatches',
          matches: [...command.sessionIds, 'unrequested'].map((session_id) => ({
            session_id,
            message_id: 'same-message',
          })),
        }
      },
    } as unknown as WakuClient
  }
  const local = client('local')
  const east = client('east')
  const task = (id: string) => ({ id }) as AgentSession
  const remote = new Map(
    ['east', 'hidden', 'failed', 'offline'].map((id) => [
      id,
      {
        client: id === 'offline' ? null : id === 'failed' ? client('failed') : east,
        task: task(id),
        detail: id,
        target: {
          hostId: id === 'hidden' ? 'east' : id,
          sessionId: id === 'hidden' ? 'second' : 'same',
          identity: {},
          projectId: 'project',
        },
      },
    ]),
  )
  const tasks = [task('same'), ...Array.from(remote.values(), (row) => row.task)]
  const visible = new Set(['same', 'east'])
  const jobs = paletteSearchJobs(local, tasks, remote, visible)
  const hits: string[] = []
  const partial = await searchPaletteMessages(
    jobs,
    'needle',
    parseSessionMessageSearch('needle'),
    (batch) => hits.push(...batch.map((match) => match.session_id)),
  )
  expect(partial).toBe(true)
  expect(calls.sort()).toEqual(['east:same', 'east:second', 'failed:same', 'local:same'])
  expect(hits.sort()).toEqual(['east', 'hidden', 'same'])
  expect(paletteSearchJobs(local, tasks, remote, visible).key).toBe(jobs.key)
  remote.get('east')!.client = client('replacement')
  expect(paletteSearchJobs(local, tasks, remote, visible).key).not.toBe(jobs.key)
})

test('qualified project filters reach each daemon with its original project IDs and quoted phrases', async () => {
  const queries: string[] = []
  const client = {
    connected: true,
    async request(command: { query: string }) {
      queries.push(command.query)
      return { type: 'sessionMessageMatches', matches: [] }
    },
  } as unknown as WakuClient
  const local = { id: 'local', project_id: 'local-id' } as AgentSession
  const task = { id: 'scoped', project_id: 'scoped-id' } as AgentSession
  const remote = new Map([
    [
      task.id,
      {
        client,
        task,
        detail: 'Team B/App',
        target: { hostId: 'ssh', identity: {}, projectId: 'remote-id', sessionId: 'task' },
      },
    ],
  ])
  const jobs = paletteSearchJobs(client, [local, task], remote, new Set())
  const query = 'project:"Team A/App" PROJECT:"Team B/App" status:idle "retry now" project:'
  await searchPaletteMessages(jobs, query, parseSessionMessageSearch(query), () => {})
  expect(queries.sort()).toEqual([
    'project:local-id status:idle "retry now" project:',
    'project:remote-id status:idle "retry now" project:',
  ])
  const moved = { ...local, project_id: 'another' }
  expect(paletteSearchJobs(client, [moved, task], remote, new Set()).key).not.toBe(jobs.key)
})
