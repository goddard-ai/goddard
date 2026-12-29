import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createGithubCommentStore } from './github-comment-store'
import { fetchGithubFixBranch } from './github-fix-fetch'
import type { InboxDetail } from './github-inbox-detail-data'
import { githubProjects, workflowProject, remoteGithubDestination } from './github-project-owner'
import { projectBrowsers, projectsTarget } from './github-browser'

const project = { id: 'repo', name: 'Example', path: '/checkout' }
const item = { projectId: 'repo', cwd: '/checkout' }
function fixture() {
  const host = {
    phase: 'connected',
    name: 'Box',
    catalog: { projects: [{ ...project, kind: undefined as string | undefined }] },
    identity: {},
    client: { connected: true } as WakuClient,
  }
  const catalogs = {
    hosts: { box: host },
    identityFor: (id: string) => (id === 'box' ? host.identity : null),
    clientFor: (id: string) => (id === 'box' ? host.client : null),
  } as unknown as Parameters<typeof githubProjects>[2]
  const remote = {
    ...project,
    owner: { kind: 'remote' as const, hostId: 'box' },
    hostIdentity: host.identity,
    recent: 0,
  }
  const projects = () => githubProjects([project], [remote], catalogs, () => undefined)
  return { host, catalogs, projects }
}

test('identical repository IDs and paths remain independently selectable by host', () => {
  const { projects, catalogs, host } = fixture()
  const choices = projects()
  const key = JSON.stringify(['box', 'repo'])
  expect(choices.map((p) => [p.key, p.name])).toEqual([
    ['repo', 'Example'],
    [key, 'Example · Box'],
  ])
  expect(projectsTarget(choices, undefined, [key], 'repo')).toBe(key)
  expect(projectsTarget(choices, 'repo', [key])).toBe('repo')
  const remote = remoteGithubDestination(choices[1]!, catalogs)
  expect(remote.client).toBe(host.client)
  expect(remote.remote?.identity).toBe(host.identity)
  expect(remote.current(item)).toBe(true)
  expect(remote.current({ ...item, cwd: '/other' })).toBe(false)
  expect(remote.current({ ...item, projectId: 'other' })).toBe(false)
})

test('remote actions stop on disconnect, client replacement, removed checkout or edited host', () => {
  const { projects, catalogs, host } = fixture()
  const choice = projects()[1]!
  const remote = remoteGithubDestination(choice, catalogs)
  host.phase = 'offline'
  expect(remote.current(item)).toBe(false)
  expect(remoteGithubDestination(choice, catalogs).client).toBeNull()
  host.phase = 'connected'
  host.client = { connected: true } as WakuClient
  expect(remote.current(item)).toBe(false)
  const rebound = remoteGithubDestination(choice, catalogs)
  expect(rebound.current(item)).toBe(true)
  host.catalog.projects[0]!.path = '/other'
  expect(rebound.current(item)).toBe(false)
  host.catalog.projects[0]!.path = project.path
  host.catalog.projects[0]!.kind = 'friends'
  expect(rebound.current(item)).toBe(false)
  host.catalog.projects[0]!.kind = undefined
  host.identity = {}
  expect(rebound.current(item)).toBe(false)
  expect(projects()).toHaveLength(1)
  expect(remoteGithubDestination(choice, catalogs).client).toBeNull()
})

test('offline Projects keeps lists only for the exact owner and reconnects with fresh reads', () => {
  const cache = projectBrowsers()
  const { host } = fixture()
  const browser = cache('host-a', project.path, host.client)!
  browser.state.issues = []
  browser.state.query = 'closed'
  expect(cache('host-a', project.path, null)?.state.issues).toEqual([])
  expect(cache('edited-host-a', project.path, null)).toBeUndefined()
  const replacement = cache('host-a', project.path, { connected: true } as WakuClient)!
  expect(replacement).not.toBe(browser)
  expect(replacement.state.query).toBe('closed')
  expect(replacement.state.issues).toBeUndefined()
  expect(replacement.state.repository).toBeUndefined()
})

test('a host edit during repository verification cancels both comment posting and PR checkout', async () => {
  const { host, catalogs, projects } = fixture()
  const lookup = Promise.withResolvers<unknown>()
  const operations: string[] = []
  host.client = {
    connected: true,
    request(command: { operation: { type: string } }) {
      operations.push(command.operation.type)
      return lookup.promise
    },
  } as unknown as WakuClient
  const owner = remoteGithubDestination(projects()[1]!, catalogs)
  const pull = { ...item, kind: 'pullRequest', detail: { summary: { number: 14 } } } as InboxDetail
  const current = () => owner.current(pull)
  const comments = createGithubCommentStore()
  comments.edit('pending draft')
  const posted = comments.post(owner.client!, pull, 'org/repo', current)
  const fetched = fetchGithubFixBranch(owner.client!, pull, 'org/repo', current)
  host.identity = {}
  lookup.resolve({
    type: 'workspace',
    result: { type: 'gitHubRepo', repo: { owner: 'org', name: 'repo' } },
  })
  await expect(fetched).rejects.toThrow('no longer matches')
  expect(await posted).toBe(false)
  expect(comments.getSnapshot().draft).toBe('pending draft')
  expect(operations).toEqual(['resolveGitHubRepo', 'resolveGitHubRepo'])
})

test('workflow links select the source checkout even with overlapping project IDs and paths', () => {
  const { projects, catalogs, host } = fixture()
  const choices = projects()
  const destination = remoteGithubDestination(choices[1]!, catalogs)
  const local = { client: host.client, current: () => true }
  expect(workflowProject(choices, local, item)).toBe(choices[0])
  expect(workflowProject(choices, destination, item)).toBe(choices[1])
  expect(workflowProject([choices[0]!], destination, item)).toBeUndefined()
  expect(workflowProject(choices, local, { ...item, cwd: '/other' })).toBeUndefined()
  host.identity = {}
  expect(workflowProject(choices, destination, item)).toBeUndefined()
})
