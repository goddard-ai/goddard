import type { WakuClient } from '@waku/client'
import { expect, test } from 'bun:test'
import { commitGithubBase, githubRemoteBase, commitIssueParts } from './git-commit-links'
const base = 'https://github.com/team/repo'
test('GitHub links use canonical HTTPS without origin user info or ports', () => {
  for (const origin of [
    'git@github.com:team/repo.git',
    'ssh://git@github.com:22/team/repo',
    'http://github.com/team/repo/',
    'https://user:example@github.com/team/repo.git',
    'git://github.com/team/repo',
  ])
    expect(githubRemoteBase(origin)).toBe(base)
})
test('missing, unrelated and malformed origins have no links', () => {
  for (const origin of [
    null,
    '',
    'https://github.com.example/team/repo',
    'https://github.com@other.com/team/repo',
    'https://github.com/team',
    'git@other.com:team/repo',
    'https://github.com/team/..',
    'https://github.com/team/repo/tree',
  ])
    expect(githubRemoteBase(origin)).toBeNull()
})
test('only standalone issue numbers link, preserving original text and u64 precision', () => {
  const text = '#007, ref#2 #abc #3b _#4 (#18446744073709551615) #18446744073709551616'
  const parts = commitIssueParts(text, base)
  expect(parts.map((p) => (typeof p === 'string' ? p : p.label)).join('')).toBe(text)
  expect(parts.filter((p) => typeof p !== 'string')).toEqual([
    { label: '#007', url: base + '/issues/7' },
    { label: '#18446744073709551615', url: base + '/issues/18446744073709551615' },
  ])
})

test('transcript commit links use the resolved checkout and reject results after reconnect', async () => {
  let interrupt = false
  let listener: ((state: string) => void) | null = null
  const calls: unknown[] = []
  const client = {
    connected: true,
    subscribeConnectionState(callback: (state: string) => void) {
      listener = callback
      callback('connected')
      return () => {
        listener = null
      }
    },
    async request(command: unknown) {
      calls.push(command)
      if (interrupt) {
        listener?.('disconnected')
        listener?.('connected')
      }
      return {
        type: 'workspace',
        result: { type: 'gitPanel', snapshot: { origin_url: 'git@github.com:team/repo.git' } },
      }
    },
  } as unknown as WakuClient
  expect(await commitGithubBase(client, '/historical')).toBe(base)
  expect(calls).toEqual([
    { type: 'workspace', operation: { type: 'inspectGitPanel', cwd: '/historical', base: null } },
  ])
  expect(listener).toBeNull()
  interrupt = true
  expect(await commitGithubBase(client, '/historical')).toBeNull()
  expect(listener).toBeNull()
})

test('a failed metadata request leaves the commit available without links', async () => {
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    request: async () => {
      throw new Error('offline')
    },
  } as unknown as WakuClient
  expect(await commitGithubBase(client, '/repo')).toBeNull()
})
