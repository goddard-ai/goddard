import { expect, test } from 'bun:test'
import type { WakuClient, PullRequestSummary } from '@waku/client'
import { closePanelTab, openPanelTab } from './panel-tabs'
import { taskPullRequestTab, readTaskPullRequest } from './task-pull-request-tab'
import { encodePanelLayout } from './panel-layout'

const summary = { number: 47, url: 'https://github.com/Owner/Repo/pull/47' } as PullRequestSummary
const make = (scope = 'task:t') => taskPullRequestTab(scope, 'p', '/project', summary)

test('a task reuses its own PR tab and draft until closed without persisting comments or a fake files tab', () => {
  const first = make()
  const state = openPanelTab({ tabs: [], selected: {} }, first)
  first.comment.edit('private draft')
  expect(openPanelTab(state, make())).toBe(state)
  const second = make('remote:host:t')
  expect(second.comment.getSnapshot().draft).toBe('')
  expect(openPanelTab(state, second).tabs).toHaveLength(2)
  const saved = encodePanelLayout(
    {
      scope: first.scope,
      storageScope: 'local',
      treeScope: 'local',
      task: 't',
      cwd: '/project',
      local: true,
    },
    state.tabs,
    first.id,
    undefined,
  )
  expect(JSON.parse(saved).surfaces).toEqual([])
  expect(saved).not.toContain('private draft')
  const reopened = openPanelTab(closePanelTab(state, first), make()).tabs[0]!
  expect(reopened.kind === 'pullRequest' && reopened.comment.getSnapshot().draft).toBe('')
})

test('task PR reads use the project and reject stale visits or a different repository with the same number', async () => {
  const tab = make()
  let url = summary.url
  let current = true
  const client = {
    async request(command: unknown) {
      expect(command).toEqual({
        type: 'workspace',
        operation: { type: 'getPullRequest', cwd: '/project', number: 47 },
      })
      return {
        type: 'workspace',
        result: { type: 'pullRequest', detail: { summary: { ...summary, url } } },
      }
    },
  } as unknown as WakuClient
  const read = () => readTaskPullRequest(client, tab, () => current)
  expect((await read())?.repo).toBe('owner/repo')
  url = 'https://github.com/Owner/Another/pull/47'
  await expect(read()).rejects.toThrow('no longer matches')
  const pending = read()
  current = false
  expect(await pending).toBeNull()
})
