import type { IssueSummary, PullRequestDetail, PullRequestSummary } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { requestClass } from './sidebar-pull-request'
import { sidebarAge } from './sidebar-age'

type Issue = Omit<IssueSummary, 'labels' | 'assignees'> & { labels: readonly string[] }

export function githubItemState(entry: Issue | PullRequestSummary, locale: DesktopLocale) {
  if ('isDraft' in entry) {
    const state = requestClass(entry)
    return {
      label: desktopText(locale, `sidebar.pull_request_${state}`),
      icon: ({ open: 'pull', closed: 'closed', merged: 'merged', draft: 'draft' } as const)[state],
      color: (
        { open: 'pullOpen', closed: 'pullClosed', merged: 'pullMerged', draft: 'pullDraft' } as const
      )[state],
    }
  }
  if (entry.state === 'open')
    return { label: desktopText(locale, 'github.issue_open'), icon: 'dirty', color: 'pullOpen' } as const
  if (entry.stateReason === 'notPlanned')
    return {
      label: desktopText(locale, 'github.issue_not_planned'),
      icon: 'notPlanned',
      color: 'pullDraft',
    } as const
  return {
    label: desktopText(locale, 'github.issue_closed'),
    icon: 'closedIssue',
    color: 'pullMerged',
  } as const
}

export function detailAge(seconds: number | null | undefined, now: number, locale: DesktopLocale) {
  return seconds == null ? null : sidebarAge(seconds * 1000, now, locale)
}

export function detailMeta(entry: Issue | PullRequestSummary, now: number, locale: DesktopLocale) {
  const context =
    'isDraft' in entry ? [entry.headBranch && entry.headBranch + ' → ' + entry.baseBranch] : entry.labels
  return [entry.author, ...context, detailAge(entry.createdAt, now, locale)].filter(Boolean).join(' · ')
}

// Inbox and Projects give us a repository URL. The task panel has the
// verified pull URL instead. In either case require the expected owner/repo.
function commitBase(webUrl: string, repo: string, number: number) {
  try {
    const url = new URL(webUrl)
    if (url.protocol !== 'https:' || url.username || url.password || !/^[\w.-]+\/[\w.-]+$/.test(repo))
      return
    let path = url.pathname.replace(/\/$/, '')
    const suffix = '/pull/' + number
    if (path.endsWith(suffix)) path = path.slice(0, -suffix.length)
    if (!path.toLowerCase().endsWith('/' + repo.toLowerCase())) return
    return url.origin + path + '/commit/'
  } catch {
    return
  }
}

export function githubCommitRows(
  detail: Pick<PullRequestDetail, 'commits'>,
  webUrl: string,
  repo: string,
  number: number,
  now: number,
  locale: DesktopLocale,
) {
  const base = commitBase(webUrl, repo, number)
  const rows = detail.commits.slice(0, 50).map((commit) => {
    const short = commit.sha.slice(0, 8)
    return {
      short,
      headline: commit.message || short,
      meta: [commit.author, detailAge(commit.authoredAt, now, locale)].filter(Boolean).join(' · '),
      url: base && /^[a-f0-9]{7,64}$/i.test(commit.sha) ? base + commit.sha : undefined,
    }
  })
  return { rows, more: detail.commits.length - rows.length }
}

export function githubCommentKey(
  event: Pick<KeyboardEvent, 'key' | 'shiftKey' | 'isComposing' | 'repeat'>,
  draft: string,
) {
  if (event.isComposing) return
  if (event.key === 'Escape' && draft) return 'clear'
  if (event.key === 'Enter' && !event.shiftKey) return event.repeat ? 'ignore' : 'submit'
}
