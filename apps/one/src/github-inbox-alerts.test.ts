import { expect, test } from 'bun:test'
import type { NotificationReason, NotificationThread } from '@waku/client'
import { createGithubInboxAlerts } from './github-inbox-alerts-core'

function thread(
  id: string,
  updatedAt: number,
  reason: NotificationReason = 'mention',
  unread = true,
): NotificationThread {
  return {
    id,
    updatedAt,
    reason,
    unread,
    repo: 'org/repo',
    repoUrl: '',
    title: id,
    subjectType: 'pullRequest',
  }
}
const tick = () => Promise.resolve().then(() => Promise.resolve())

test('initial page primes silently; only new high-signal unread updates raise banners', async () => {
  const delivered: string[] = []
  const alerts = createGithubInboxAlerts(
    async (item, current) => {
      if (current()) delivered.push(`${item.id}:${item.updatedAt}`)
    },
    () => true,
  )
  alerts.start()
  alerts.observe([thread('existing', 1), thread('comment', 1, 'comment')])
  await tick()
  expect(delivered).toEqual([])
  alerts.observe([
    thread('existing', 1),
    thread('comment', 2, 'comment'),
    thread('new', 1, 'reviewRequested'),
    thread('read', 1, 'mention', false),
  ])
  await tick()
  expect(delivered).toEqual(['new:1'])
  alerts.observe([thread('existing', 2), thread('new', 1, 'reviewRequested')])
  await tick()
  expect(delivered).toEqual(['new:1', 'existing:2'])
  alerts.observe([thread('existing', 2), thread('new', 1, 'reviewRequested')])
  await tick()
  expect(delivered).toEqual(['new:1', 'existing:2'])
  alerts.stop()
})

test('pending permission cannot publish a read, replaced, or stopped notification', async () => {
  let release!: () => void
  const permission = new Promise<void>((resolve) => {
    release = resolve
  })
  let unread = true
  const delivered: string[] = []
  const alerts = createGithubInboxAlerts(
    async (item, current) => {
      if (!current()) return
      await permission
      if (current()) delivered.push(item.id)
    },
    () => unread,
  )
  alerts.start()
  alerts.observe([])
  alerts.observe([thread('new', 1)])
  await tick()
  unread = false
  release()
  await tick()
  expect(delivered).toEqual([])
  alerts.observe([thread('new', 2)])
  alerts.stop()
  await tick()
  expect(delivered).toEqual([])
})

test('removing a thread forgets its old version and a restart primes again', async () => {
  const delivered: string[] = []
  const alerts = createGithubInboxAlerts(
    async (item, current) => {
      if (current()) delivered.push(item.id)
    },
    () => true,
  )
  alerts.start()
  alerts.observe([thread('a', 1)])
  alerts.observe([])
  alerts.observe([thread('a', 1)])
  await tick()
  expect(delivered).toEqual(['a'])
  alerts.stop()
  alerts.start()
  alerts.observe([thread('b', 1)])
  await tick()
  expect(delivered).toEqual(['a'])
  alerts.stop()
})
