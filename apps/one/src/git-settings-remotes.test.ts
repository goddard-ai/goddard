import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { repositoryRemotes } from './git-settings-remotes'

function fixture() {
  const pending: ReturnType<typeof Promise.withResolvers<unknown>>[] = []
  const requests: unknown[] = []
  const client = {
    connected: true,
    request(command: unknown) {
      requests.push(command)
      const response = Promise.withResolvers<unknown>()
      pending.push(response)
      return response.promise
    },
  } as unknown as WakuClient
  return { client, pending, requests }
}

test('origin is initially visible without fetching and explicit expansion fetches once', async () => {
  const { client, pending, requests } = fixture()
  const groups = repositoryRemotes(client, 'one', '/repo')
  expect([...groups.state.expanded]).toEqual(['origin'])
  await groups.toggle('origin')
  expect(requests).toEqual([])
  const loading = groups.toggle('origin')
  expect([...groups.state.fetching]).toEqual(['origin'])
  expect([...groups.state.expanded]).toEqual(['origin'])
  await groups.toggle('origin')
  await groups.toggle('origin')
  expect(requests).toEqual([
    { type: 'workspace', operation: { type: 'fetchRemote', cwd: '/repo', remote: 'origin' } },
  ])
  pending[0]!.resolve({ type: 'workspace', result: { type: 'ack' } })
  await loading
  expect(groups.state.revision).toBe(1)
  expect([...groups.state.fetching]).toEqual([])
  const revisited = repositoryRemotes(client, 'one', '/repo')
  await revisited.toggle('origin')
  await revisited.toggle('origin')
  expect(requests.length).toBe(1)
})

test('overlapping refreshes settle independently without reopening collapsed groups or crossing repositories', async () => {
  const { client, pending } = fixture()
  const groups = repositoryRemotes(client, 'one', '/repo')
  const first = groups.toggle('upstream')
  const second = groups.toggle('mirror')
  await groups.toggle('mirror')
  pending[1]!.reject(new Error('offline'))
  await second
  expect(groups.state.revision).toBe(1)
  expect([...groups.state.expanded]).toEqual(['origin', 'upstream'])
  expect([...groups.state.fetching]).toEqual(['upstream'])
  pending[0]!.resolve({ type: 'workspace', result: { type: 'ack' } })
  await first
  expect(groups.state.revision).toBe(2)
  expect(repositoryRemotes(client, 'two', '/repo').state.revision).toBe(0)
  expect(repositoryRemotes(client, 'one', '/moved').state.revision).toBe(0)
  expect(repositoryRemotes(fixture().client, 'one', '/repo').state.revision).toBe(0)
})

test('option-like remote names can be browsed without becoming fetch flags', async () => {
  const { client, requests } = fixture()
  const groups = repositoryRemotes(client, 'one', '/repo')
  await groups.toggle('--all')
  expect(groups.state.expanded.includes('--all')).toBe(true)
  expect(requests.length).toBe(0)
})
