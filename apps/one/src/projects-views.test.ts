import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  projectsLocation,
  restoreProjectsTarget,
  createDesktopNavigationHistory,
} from './desktop-navigation-history'
import { projectBrowsers } from './github-browser'
import { createProjectsViews } from './projects-views'

const local = { key: 'repo', id: 'repo', name: 'Example', path: '/checkout' }
const remote = { ...local, key: 'remote-repo', remote: { hostId: 'box', identity: {} } }

test('Back and Forward visit both checkouts but only the local Projects page survives restart', () => {
  const history = createDesktopNavigationHistory()
  const task = { kind: 'task', id: 'repo' } as const
  const here = projectsLocation(local)
  const there = projectsLocation(remote)
  history.visit(task)
  history.visit(here)
  history.visit(there)
  history.visit(task)
  const exists = () => true
  for (const target of [there, here, task]) {
    expect(history.begin(-1, exists)).toEqual(target)
    history.visit(target)
  }
  expect(history.snapshot(() => true)).toEqual({
    back: [],
    forward: ['repo', { kind: 'projects', id: 'repo', path: '/checkout' }],
  })
  for (const target of [here, there, task]) {
    expect(history.begin(1, exists)).toEqual(target)
    history.visit(target)
  }
})

test('history skips disabled Projects, removed checkouts and repointed hosts', () => {
  const target = projectsLocation(remote)
  expect(restoreProjectsTarget(target, true, [remote])).toBe(remote)
  expect(restoreProjectsTarget(target, false, [remote])).toBeUndefined()
  expect(restoreProjectsTarget(target, true, [local])).toBeUndefined()
  expect(restoreProjectsTarget(target, true, [{ ...remote, path: '/other' }])).toBeUndefined()
  const replaced = { ...remote, remote: { ...remote.remote, identity: {} } }
  expect(restoreProjectsTarget(target, true, [replaced])).toBeUndefined()
  const history = createDesktopNavigationHistory()
  history.visit(projectsLocation(local))
  history.visit(target)
  history.visit(projectsLocation(replaced))
  expect(
    history.begin(
      -1,
      (entry) => entry.kind === 'projects' && !!restoreProjectsTarget(entry, true, [local, replaced]),
    ),
  ).toEqual(projectsLocation(local))
})

test('window views remember independent filters, query and review selection without caching daemon data', () => {
  const views = createProjectsViews()
  const first = views('local')
  first.filters.tab = 'review'
  first.filters.review = 'commit'
  first.filters.issues = 'bug'
  first.query = 'closed'
  first.selection = { keys: new Set(['sha']), anchor: 'sha' }
  expect(views('local').filters).toEqual({ tab: 'review', review: 'commit', issues: 'bug' })
  expect(views('local').selection.anchor).toBe('sha')
  expect(views('remote').filters.tab).toBeUndefined()
  expect(createProjectsViews()('local').selection.keys.size).toBe(0)
  const browser = projectBrowsers()('local', local.path, {} as WakuClient, views('local').query)
  expect(browser?.state.query).toBe('closed')
  expect(browser?.state.issues).toBeUndefined()
})
