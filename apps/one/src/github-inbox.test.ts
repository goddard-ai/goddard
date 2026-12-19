import { expect, test } from 'bun:test'
import type { NotificationThread } from '@waku/client'
import {
  pullRequestNotificationKey,
  unreadNotificationSubjects,
  startGithubInboxPolling,
} from './github-inbox'

function thread(repo: string, number: number | null, unread: boolean): NotificationThread {
  return {
    id: `${repo}/${number}`,
    repo,
    repoUrl: '',
    title: '',
    subjectType: 'pullRequest',
    reason: 'comment',
    number,
    unread,
    updatedAt: 1,
  }
}

test('unread notification subjects match attributed PRs by repository and number', () => {
  const subjects = unreadNotificationSubjects([
    thread('Owner/Project', 42, true),
    thread('Owner/Project', 43, false),
    thread('other/project', 42, true),
    thread('Owner/Project', null, true),
  ])
  expect(
    subjects.has(pullRequestNotificationKey('https://github.example/owner/PROJECT/pull/42')!),
  ).toBe(true)
  expect(
    subjects.has(pullRequestNotificationKey('https://github.example/owner/project/pull/43')!),
  ).toBe(false)
  expect(
    subjects.has(pullRequestNotificationKey('https://github.example/owner/other/pull/42')!),
  ).toBe(false)
  expect(pullRequestNotificationKey('https://github.example/owner/project/issues/42')).toBeNull()
})

test('stopping polling discards a late daemon response', async () => {
  let resolve!: (value: unknown) => void
  const response = new Promise((done) => {
    resolve = done
  })
  let requests = 0
  let published = false
  const client = {
    request: () => {
      requests++
      return response
    },
  } as unknown as import('@waku/client').WakuClient
  const stop = startGithubInboxPolling(client, () => {
    published = true
  })
  expect(requests).toBe(1)
  stop()
  resolve({
    type: 'workspace',
    result: {
      type: 'notifications',
      poll: { status: 'changed', threads: [thread('owner/repo', 1, true)] },
    },
  })
  await response
  await Promise.resolve()
  expect(published).toBe(false)
})

test('a successful poll publishes the unread subjects from the daemon', async () => {
  let command: any
  let resolvePublished!: (subjects: ReadonlySet<string>) => void
  const published = new Promise<ReadonlySet<string>>((resolve) => {
    resolvePublished = resolve
  })
  const client = {
    request: async (value: unknown) => {
      command = value
      return {
        type: 'workspace',
        result: {
          type: 'notifications',
          poll: {
            status: 'changed',
            threads: [thread('owner/repo', 2, true), thread('owner/repo', 3, false)],
            poll_interval_seconds: 60,
          },
        },
      }
    },
  } as unknown as import('@waku/client').WakuClient
  const stop = startGithubInboxPolling(client, resolvePublished)
  const subjects = await published
  stop()
  expect(command.operation).toMatchObject({ type: 'listNotifications', all: false })
  expect([...subjects]).toEqual(['owner/repo#2'])
})
