import { expect, test } from 'bun:test'
import type { WakuClient, IssueTemplate, WorkspaceOperation } from '@waku/client'
import {
  createGithubIssue,
  issueFields,
  issueTemplateLink,
  issueTemplates,
  type IssueTarget,
} from './github-new-issue'

const repo = { owner: 'team', name: 'repo', webUrl: 'https://github.example/team/repo' }
const template: IssueTemplate = {
  name: 'Bug report',
  titlePrefix: '[Bug]',
  labels: ['bug', 'help wanted'],
  assignees: ['cat', 'dog'],
  body: '## Steps\n\n',
  filename: 'bug report.md',
  kind: 'markdown',
}
const ready = () => true
const created = { type: 'issueCreated', number: 13, url: repo.webUrl + '/issues/13' }
const repository = { type: 'gitHubRepo', repo, availability: 'ready' }

function fixture(...results: unknown[]) {
  const calls: WorkspaceOperation[] = []
  const client = {
    connected: true,
    async request({ operation }: { operation: WorkspaceOperation }) {
      calls.push(operation)
      const result = results.shift()
      if (result instanceof Error) throw result
      return { type: 'workspace', result }
    },
  } as unknown as WakuClient
  const target: IssueTarget = { client, cwd: '/remote/worktree', current: ready }
  return { target, calls, form: { target, repo } }
}

test('issue templates preserve the host blank policy, prefix, body and metadata', async () => {
  const { target, calls } = fixture(repository, {
    type: 'issueTemplates',
    entries: [template],
    blank_issues_enabled: false,
  })
  const result = await issueTemplates(target, 'en', ready)
  expect(result?.blank).toBe(false)
  expect(issueFields(result?.entries[0])).toEqual({
    title: '[Bug] ',
    body: template.body,
    labels: 'bug, help wanted',
    assignees: 'cat, dog',
    milestone: '',
  })
  expect(issueFields({ ...template, titlePrefix: '[Bug] ' }).title).toBe('[Bug] ')
  expect(calls).toEqual([
    { type: 'resolveGitHubRepo', cwd: target.cwd },
    { type: 'listIssueTemplates', cwd: target.cwd },
  ])
})

test('scan errors allow a blank form only after successful repository resolution', async () => {
  const { target } = fixture(repository, new Error('template scan failed'))
  expect(await issueTemplates(target, 'en', ready)).toMatchObject({ entries: [], blank: true })
  for (const availability of ['missingCli', 'unauthenticated', 'unavailable', 'ready']) {
    const missing = fixture({ type: 'gitHubRepo', availability, repo: null })
    await expect(issueTemplates(missing.target, 'en', ready)).rejects.toThrow()
    expect(missing.calls).toHaveLength(1)
  }
  const canceled = fixture(repository)
  expect(await issueTemplates(canceled.target, 'en', () => false)).toBeUndefined()
  expect(canceled.calls).toHaveLength(1)
})

test('YAML templates use the enterprise host and contacts must be valid HTTPS links', () => {
  expect(issueTemplateLink(repo, { ...template, kind: 'yamlForm', filename: 'issue #1&x.yml' })).toBe(
    repo.webUrl + '/issues/new?template=issue%20%231%26x.yml',
  )
  const contact = { ...template, kind: 'contactLink' as const }
  expect(issueTemplateLink(repo, { ...contact, url: 'https://support.example/help' })).toBe(
    'https://support.example/help',
  )
  for (const url of ['file:///tmp/test', 'https://user@example.org', 'bad'])
    expect(issueTemplateLink(repo, { ...contact, url })).toBeUndefined()
  expect(issueTemplateLink(repo, template)).toBeUndefined()
})

test('create validates title and sends trimmed fields exactly once to the originating worktree', async () => {
  const { form, calls, target } = fixture(repository, created)
  await expect(createGithubIssue(form, issueFields(), 'en', ready)).rejects.toThrow(
    'Give the issue a title',
  )
  expect(calls).toEqual([])
  const result = await createGithubIssue(
    form,
    {
      title: ' Title ',
      body: '  **body** \n',
      labels: ' bug, , help wanted ',
      assignees: ' ,cat,',
      milestone: '  ',
    },
    'en',
    ready,
  )
  expect(calls).toEqual([
    { type: 'resolveGitHubRepo', cwd: target.cwd },
    {
      type: 'createIssue',
      cwd: target.cwd,
      input: {
        title: 'Title',
        body: '**body**',
        labels: ['bug', 'help wanted'],
        assignees: ['cat'],
        milestone: null,
      },
    },
  ])
  expect(result).toEqual({ target, number: 13, url: created.url })
})

test('no issue is filed after disconnect, project replacement, repository changes or dismissal during preflight', async () => {
  const draft = issueFields(template)
  const stale = fixture(repository)
  stale.target.current = () => false
  await expect(createGithubIssue(stale.form, draft, 'en', ready)).rejects.toThrow()
  expect(stale.calls).toEqual([])
  const missing = fixture(repository)
  missing.target.client = null
  await expect(createGithubIssue(missing.form, draft, 'en', ready)).rejects.toThrow()
  const changed = fixture({ ...repository, repo: { ...repo, name: 'another' } })
  await expect(createGithubIssue(changed.form, draft, 'en', ready)).rejects.toThrow()
  expect(changed.calls).toHaveLength(1)
  const canceled = fixture(repository)
  expect(await createGithubIssue(canceled.form, draft, 'en', () => false)).toBeUndefined()
  expect(canceled.calls).toHaveLength(1)
})

test('late creation stays confirmed, uncertain replies do not repeat or open a different issue', async () => {
  const late = fixture(repository, { ...created, number: null })
  let active = true
  const result = await createGithubIssue(late.form, issueFields(template), 'en', () => {
    const wasActive = active
    active = false
    return wasActive
  })
  expect(result?.url).toBe(created.url)
  expect(result?.number).toBeNull()
  for (const reply of [
    { ...created, url: 'https://other.example/issues/13' },
    { ...created, number: 17 },
    { type: 'ack' },
    new Error('offline'),
  ]) {
    const { form, calls } = fixture(repository, reply)
    await expect(createGithubIssue(form, issueFields(template), 'en', ready)).rejects.toThrow()
    expect(calls).toHaveLength(2)
  }
})

test('terminal subdirectories resolve their checkout before reading templates and cannot drift to another daemon', async () => {
  const identity = { type: 'branchMetadata', snapshot: { repository: '/checkout' } }
  const { target, calls } = fixture(identity, repository, {
    type: 'issueTemplates',
    entries: [],
    blank_issues_enabled: true,
  })
  const result = await issueTemplates(
    { ...target, cwd: '/checkout/subdir', resolveRoot: true },
    'en',
    ready,
  )
  expect(result?.form.target.cwd).toBe('/checkout')
  expect(calls).toEqual([
    { type: 'inspectBranchMetadata', cwd: '/checkout/subdir', identity_only: true },
    { type: 'resolveGitHubRepo', cwd: '/checkout' },
    { type: 'listIssueTemplates', cwd: '/checkout' },
  ])
  const canceled = fixture(identity)
  expect(
    await issueTemplates({ ...canceled.target, resolveRoot: true }, 'en', () => false),
  ).toBeUndefined()
  expect(canceled.calls).toHaveLength(1)
})
