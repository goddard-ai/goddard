import type { SubmittedCommit, WakuClient } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { readCommitReview } from './workspace-review-data'

export type SubmissionOwner = {
  host: string | null
  client: WakuClient
  current(): boolean
}
export type Submission = {
  owner: SubmissionOwner
  commit: SubmittedCommit
  key: string
  project: string
  subject: string
}
export type SubmissionProject = { key: string; label: string }
export type SubmissionFeed = { rows: Submission[]; unavailable: boolean }

export function submissionOwners(
  local: WakuClient | null,
  currentLocal: () => WakuClient | null,
  catalogs?: WorkspaceCatalogs,
  currentCatalogs?: () => WorkspaceCatalogs | null,
) {
  const owners: SubmissionOwner[] = []
  let offline = !local?.connected
  if (local?.connected)
    owners.push({
      host: null,
      client: local,
      current: () => local.connected && currentLocal() === local,
    })
  if (catalogs) {
    for (const host of Object.keys(catalogs.hosts)) {
      const client = catalogs.clientFor(host)
      const identity = catalogs.identityFor(host)
      if (!client?.connected || !identity) {
        offline = true
        continue
      }
      owners.push({
        host,
        client,
        current: () =>
          (!currentCatalogs || currentCatalogs() === catalogs) &&
          client.connected &&
          catalogs.clientFor(host) === client &&
          catalogs.identityFor(host) === identity,
      })
    }
  }
  return { owners, offline }
}

export async function readSubmissions({
  owners,
  offline,
}: ReturnType<typeof submissionOwners>): Promise<SubmissionFeed> {
  const batches = await Promise.all(
    owners.map(async (owner) => {
      if (!owner.current()) return null
      try {
        const reply = await owner.client.request({ type: 'listSubmittedCommits' })
        return reply.type === 'submittedCommits' ? reply.commits : null
      } catch {
        return null
      }
    }),
  )
  const rows: Submission[] = []
  let unavailable = offline
  // A fast host can disconnect while a slower sibling is still loading.
  owners.forEach((owner, index) => {
    const commits = batches[index]
    if (!commits || !owner.current()) {
      unavailable = true
      return
    }
    for (const commit of commits) {
      rows.push({
        owner,
        commit,
        key: JSON.stringify([owner.host, commit.projectId, commit.sha]),
        project: JSON.stringify([owner.host, commit.projectId]),
        subject: commit.subject.toLowerCase(),
      })
    }
  })
  rows.sort((a, b) => b.commit.submittedAt - a.commit.submittedAt)
  return { rows, unavailable }
}

export function submissionProjects(rows: Submission[], selected?: SubmissionProject) {
  const projects = new Map<string, SubmissionProject>()
  for (const row of rows) {
    if (!projects.has(row.project))
      projects.set(row.project, { key: row.project, label: row.commit.projectName })
  }
  if (selected && !projects.has(selected.key)) projects.set(selected.key, selected)
  return [...projects.values()].sort(
    (a, b) => a.label.toLowerCase().localeCompare(b.label.toLowerCase()) || a.key.localeCompare(b.key),
  )
}

export function filterSubmissions(rows: Submission[], query: string, project?: string) {
  const needle = query.trim().toLowerCase()
  if (!needle && project === undefined) return rows
  return rows.filter(
    (row) => (project === undefined || project === row.project) && row.subject.includes(needle),
  )
}

export function submissionAge(now: number, submitted: number) {
  const seconds = Math.max(0, Math.floor(now - submitted))
  if (seconds < 60) return seconds + 's'
  if (seconds < 3600) return Math.floor(seconds / 60) + 'm'
  if (seconds < 86400) return Math.floor(seconds / 3600) + 'h'
  return Math.floor(seconds / 86400) + 'd'
}

export async function readSubmissionDiff({ owner, commit }: Submission) {
  if (!owner.current()) return null
  const result = await readCommitReview(owner.client, commit.workspace, commit.sha)
  return owner.current() ? result : null
}
