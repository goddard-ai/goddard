import type { GitHubRepoRef, IssueTemplate, WakuClient } from '@waku/client'
import { gitRoot } from './git-file-content'
import type { GithubProject } from './github-project-owner'
import { desktopText, type DesktopLocale } from './desktop-language'
import { repositoryHint, githubItemUrl } from './github-browser'

export class IssueProjectRequired extends Error {}

export type IssueTarget = {
  resolveRoot?: boolean
  cwd: string
  project?: GithubProject
  client: WakuClient | null
  current(): boolean
}

export type IssueForm = {
  target: IssueTarget
  repo: GitHubRepoRef
  template?: IssueTemplate
}

export type CreatedIssue = {
  target: IssueTarget
  number: number | null
  url: string
}

async function resolveRepo(target: IssueTarget, locale: DesktopLocale) {
  const disconnected = desktopText(locale, 'errors.daemon_disconnected')
  if (!target.client?.connected || !target.current()) throw new Error(disconnected)
  const reply = await target.client.request({
    type: 'workspace',
    operation: { type: 'resolveGitHubRepo', cwd: target.cwd },
  })
  if (!target.current()) throw new Error(disconnected)
  if (reply.type !== 'workspace' || reply.result.type !== 'gitHubRepo')
    throw new Error(desktopText(locale, 'github.unavailable'))
  const { repo, availability } = reply.result
  if (!repo || availability !== 'ready')
    throw new Error(desktopText(locale, repositoryHint({ availability, repo: null })!))
  return repo
}

export async function issueTemplates(target: IssueTarget, locale: DesktopLocale, active: () => boolean) {
  if (target.resolveRoot) {
    if (!target.client?.connected || !target.current())
      throw new Error(desktopText(locale, 'errors.daemon_disconnected'))
    try {
      const cwd = await gitRoot(target.client, target.cwd)
      if (!active()) return
      target = { ...target, cwd }
    } catch {
      if (!target.current()) throw new Error(desktopText(locale, 'errors.daemon_disconnected'))
      throw new IssueProjectRequired()
    }
  }
  const repo = await resolveRepo(target, locale)
  if (!active()) return
  const form: IssueForm = { repo, target }
  try {
    const response = await target.client!.request({
      type: 'workspace',
      operation: { type: 'listIssueTemplates', cwd: target.cwd },
    })
    if (response.type === 'workspace' && response.result.type === 'issueTemplates')
      return { form, entries: response.result.entries, blank: response.result.blank_issues_enabled }
  } catch {
    // A failed template scan still allows the ordinary blank issue form.
  }
  return { form, entries: [], blank: true }
}

function webUrl(value?: string | null) {
  if (!value) return
  try {
    const url = new URL(value)
    if (url.protocol === 'https:' && !url.username && !url.password) return url
  } catch {}
}

export function issueTemplateLink(repo: GitHubRepoRef, template: IssueTemplate) {
  if (template.kind === 'contactLink') return webUrl(template.url)?.href
  if (template.kind !== 'yamlForm') return
  const url = webUrl(repo.webUrl)
  if (!url) return
  url.pathname = url.pathname.replace(/\/$/, '') + '/issues/new'
  url.search = '?template=' + encodeURIComponent(template.filename)
  url.hash = ''
  return url.href
}

export function issueFields(template?: IssueTemplate) {
  const prefix = template?.titlePrefix ?? ''
  return {
    title: prefix && !/\s$/.test(prefix) ? prefix + ' ' : prefix,
    body: template?.body ?? '',
    labels: template?.labels.join(', ') ?? '',
    assignees: template?.assignees.join(', ') ?? '',
    milestone: '',
  }
}

export type IssueFields = ReturnType<typeof issueFields>

export async function createGithubIssue(
  form: IssueForm,
  fields: IssueFields,
  locale: DesktopLocale,
  active: () => boolean,
): Promise<CreatedIssue | undefined> {
  const { target } = form
  const title = fields.title.trim()
  if (!title) throw new Error(desktopText(locale, 'issue.title_required'))
  const list = (text: string) =>
    text
      .split(',')
      .map((item) => item.trim())
      .filter(Boolean)
  const input = {
    title,
    body: fields.body.trim(),
    labels: list(fields.labels),
    assignees: list(fields.assignees),
    milestone: fields.milestone.trim() || null,
  }
  const repo = await resolveRepo(target, locale)
  if (!active()) return
  if (
    !target.current() ||
    repo.webUrl !== form.repo.webUrl ||
    repo.owner !== form.repo.owner ||
    repo.name !== form.repo.name
  )
    throw new Error('The checkout changed. Reopen the issue form.')
  const response = await target
    .client!.request(
      {
        type: 'workspace',
        operation: { type: 'createIssue', cwd: target.cwd, input },
      },
      undefined,
      undefined,
      { timeoutMs: 60000 },
    )
    .catch((cause) => {
      const reason = cause instanceof Error ? cause.message + ' ' : ''
      throw new Error(reason + 'Check GitHub before retrying.')
    })
  if (response.type !== 'workspace' || response.result.type !== 'issueCreated')
    throw new Error('Issue creation was not confirmed. Check GitHub before retrying.')
  const { number, url } = response.result
  const expected = number && githubItemUrl(repo.webUrl, 'issue', number)
  const address = webUrl(url)
  if (
    !address ||
    (expected && address.href !== expected) ||
    address.origin !== webUrl(repo.webUrl)?.origin
  )
    throw new Error('Check GitHub for the new issue. Its link could not be verified.')
  return { target, number, url: address.href }
}
