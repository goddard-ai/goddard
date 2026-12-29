import { expect, test } from 'bun:test'
import type { NotificationThread } from '@waku/client'
import type { One } from 'one'
import { createGithubInboxDelivery } from './github-inbox-delivery'

const item: NotificationThread = {
  id: '23',
  title: 'Review this change',
  repo: 'org/repo',
  repoUrl: '',
  reason: 'mention',
  subjectType: 'pullRequest',
  unread: true,
  updatedAt: 5,
}

test('requests permission once and delivers stable inbox banners', async () => {
  let requests = 0
  const scheduled: any[] = []
  const host = {
    getPermissions: async () => ({ granted: false, status: 'undetermined', canAskAgain: true }),
    requestPermissions: async () => {
      requests++
      return { granted: true }
    },
    schedule: async (input: unknown) => {
      scheduled.push(input)
    },
  } as unknown as typeof One.Notifications
  const deliver = createGithubInboxDelivery(host, 'local')
  await Promise.all([deliver(item, () => true), deliver({ ...item, id: '24' }, () => true)])
  expect(requests).toBe(1)
  expect(scheduled).toHaveLength(2)
  expect(scheduled[0]).toMatchObject({
    identifier: 'github-notification-23',
    content: {
      title: 'Review this change',
      body: 'org/repo · Mentioned',
      data: { githubThreadId: '23', daemonIdentity: 'local' },
      sound: true,
    },
    trigger: null,
  })
})

test('does not deliver when permission is denied or the event becomes stale', async () => {
  let resolve!: (value: any) => void
  const permission = new Promise<any>((done) => {
    resolve = done
  })
  let current = true
  let count = 0
  const host = {
    getPermissions: () => permission,
    requestPermissions: async () => ({ granted: false }),
    schedule: async () => {
      count++
    },
  } as unknown as typeof One.Notifications
  const deliver = createGithubInboxDelivery(host, 'local')
  const pending = deliver(item, () => current)
  current = false
  resolve({ granted: true })
  await pending
  expect(count).toBe(0)
  const denied = createGithubInboxDelivery(
    {
      ...host,
      getPermissions: async () => ({ granted: false, status: 'denied', canAskAgain: false }),
    } as unknown as typeof One.Notifications,
    'local',
  )
  await denied(item, () => true)
  expect(count).toBe(0)
})

test('the same inbox thread has independent banners across preview profiles', async () => {
  const identifiers: string[] = []
  const host = {
    getPermissions: async () => ({ granted: true }),
    schedule: async ({ identifier }: { identifier: string }) => identifiers.push(identifier),
  } as unknown as typeof One.Notifications
  for (const profile of ['first', 'second', null]) {
    await createGithubInboxDelivery(host, Promise.resolve(profile))(item, () => true)
  }
  expect(identifiers).toEqual([
    'profile-first-github-notification-23',
    'profile-second-github-notification-23',
  ])
})
