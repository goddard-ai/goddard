import { expect, test } from 'bun:test'
import type { WakuClient, WorkspaceOperation } from '@waku/client'
import {
  activityEnabled,
  activityLines,
  activityRows,
  githubActivity,
  runAppearance,
} from './github-activity'
import { githubBrowser } from './github-browser'
import { gitExperiments } from './daemon-settings'
import { desktopText } from './desktop-language'
import { gitShortcutProfile, gitShortcuts } from './git-shortcuts'

function fixture() {
  const requests: WorkspaceOperation[] = []
  const pending: ReturnType<typeof Promise.withResolvers<unknown>>[] = []
  const client = {
    connected: true,
    request({ operation }: { operation: WorkspaceOperation }) {
      requests.push(operation)
      const next = Promise.withResolvers<unknown>()
      pending.push(next)
      return next.promise
    },
  } as unknown as WakuClient
  const timers = new Set<() => void>()
  const activity = githubActivity('/repo', (callback, delay) => {
    expect(delay).toBe(20000)
    timers.add(callback)
    return () => timers.delete(callback)
  })
  async function reply(index: number, result: unknown) {
    pending[index]!.resolve({ type: 'workspace', result })
    await pending[index]!.promise
    await Promise.resolve()
  }
  return { client, requests, timers, activity, reply, pending }
}

const active = {
  databaseId: 12,
  status: 'queued',
  name: 'Build',
  headBranch: 'feature/demo',
  displayTitle: 'New command',
}
const release = { name: 'Winter', tagName: 'v4.2' }
const list = { type: 'gitHubActivity', runs: [active], releases: [release] }

test('Activity alone resolves the repo without requesting issues or pull requests', async () => {
  const { client, reply, requests } = fixture()
  const browser = githubBrowser(client, '/repo')
  const result = browser.refresh(false)
  await reply(0, { type: 'gitHubRepo', repo: null, availability: 'missingCli' })
  await result
  expect(browser.state.repository?.availability).toBe('missingCli')
  expect(requests).toEqual([{ type: 'resolveGitHubRepo', cwd: '/repo' }])
  expect(activityEnabled({}, false)).toBe(false)
  expect(activityEnabled({}, true)).toBe(true)
  expect(activityEnabled({ github_enabled: true }, false)).toBe(true)
  expect(activityEnabled({ github_enabled: true, github_activity_enabled: false }, true)).toBe(false)
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const title = desktopText(locale, 'experiments.github_activity_title')
    expect(gitExperiments(title, true, locale)).toContain('githubActivity')
    expect(gitExperiments(title, false, locale)).toEqual([])
  }
  const shortcuts = gitShortcuts(gitShortcutProfile('ProjectsPage'))
  expect(
    shortcuts.match(
      { key: '3', metaKey: true, altKey: true, ctrlKey: false, shiftKey: false },
      false,
      true,
    ),
  ).toBe('activity')
})

test('active runs refresh on the desktop cadence with selected run details and stop on completion', async () => {
  const { activity, client, timers, requests, reply } = fixture()
  const stop = activity.start(client, () => true)
  await reply(0, list)
  expect(timers.size).toBe(1)
  const detail = activity.select({ run: 12 })
  await reply(1, { type: 'gitHubWorkflowRun', detail: active })
  await detail
  expect(activity.state.detail).toEqual(active)
  const poll = Array.from(timers)[0]!
  poll()
  expect(activity.state.runs).toEqual([active])
  expect(activity.state.detail).toBeUndefined()
  expect(requests.slice(2)).toEqual([
    { type: 'listGitHubActivity', cwd: '/repo' },
    { type: 'getGitHubWorkflowRun', cwd: '/repo', run_id: 12 },
  ])
  const done = { ...active, status: 'completed', conclusion: 'success' }
  await reply(2, { ...list, runs: [done] })
  await reply(3, { type: 'gitHubWorkflowRun', detail: done })
  expect(activity.state.detail).toEqual(done)
  expect(timers.size).toBe(0)
  stop()
  poll()
  expect(requests).toHaveLength(4)
})

test('newer lists and detail selections win independently, and leaving cancels polling', async () => {
  const { activity, client, timers, requests, reply } = fixture()
  const stop = activity.start(client, () => true)
  const newer = activity.refresh()
  await reply(1, { ...list, releases: null })
  await newer
  await reply(0, { ...list, runs: [] })
  expect(activity.state.releases).toBeNull()
  expect(activity.state.runs).toEqual([active])
  const run = activity.select({ run: 12 })
  const tag = activity.select({ tag: 'v4.2' })
  expect(requests[3]).toEqual({ type: 'getGitHubRelease', cwd: '/repo', tag: 'v4.2' })
  await reply(3, { type: 'gitHubRelease', detail: release })
  await tag
  await reply(2, { type: 'gitHubWorkflowRun', detail: active })
  await run
  expect(activity.state.detail).toEqual(release)
  Array.from(timers)[0]!()
  expect(requests).toHaveLength(5)
  await reply(4, list)
  expect(timers.size).toBe(1)
  stop()
  expect(timers.size).toBe(0)
})

test('ownership changes suppress late activity and detail reads, including across reconnects', async () => {
  const { activity, client, timers, requests, reply } = fixture()
  let valid = true
  const stop = activity.start(client, () => valid)
  const detail = activity.select({ run: 12 })
  valid = false
  await reply(0, list)
  await reply(1, { type: 'gitHubWorkflowRun', detail: active })
  await detail
  await activity.refresh()
  expect(requests).toHaveLength(2)
  expect(activity.state.detail).toBeUndefined()
  expect(activity.state.runs).toBeUndefined()
  expect(timers.size).toBe(0)
  stop()
  activity.start(client, () => true)
  await reply(2, { ...list, runs: [] })
  await reply(3, { type: 'gitHubWorkflowRun', detail: { ...active, databaseId: 99 } })
  expect(activity.state.detail).toBeNull()
})

test('Activity filters list metadata and shows conclusions ahead of run status', () => {
  for (const term of ['build', 'New', 'DEMO']) expect(activityRows([active], term)).toEqual([active])
  expect(activityRows([active], 'queued')).toEqual([])
  for (const term of ['WINTER', '4.2']) expect(activityRows([release], term)).toEqual([release])
  expect(runAppearance({ ...active, conclusion: '' })).toEqual({ status: 'queued', tone: 'active' })
  expect(runAppearance({ ...active, conclusion: 'timed_out' }).tone).toBe('failure')
  expect(runAppearance({ ...active, conclusion: 'neutral' }).tone).toBe('muted')
})

test('release details retain the first 200 lines and failure logs the last 500 in original order', () => {
  const lines = Array.from({ length: 501 }, (_, index) => String(index))
  const text = lines.join('\r\n') + '\r\n'
  expect(activityLines(text, 'release')).toEqual({ lines: lines.slice(0, 200), truncated: true })
  expect(activityLines(text, 'log')).toEqual({ lines: lines.slice(1), truncated: true })
  expect(activityLines(lines.slice(0, 500).join('\n'), 'log').truncated).toBe(false)
  expect(activityLines('a\n\nb\n', 'release').lines).toEqual(['a', '', 'b'])
})
