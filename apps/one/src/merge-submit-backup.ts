import type {
  MergeSubmitBackupProject as BackupInfo,
  MergeSubmitBackupRemote as Remote,
  MergeSubmitBackupTarget as Target,
} from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { desktopText, type DesktopLocale } from './desktop-language'
import { abbreviateHomePath } from './home-path'
import type { SyncProject } from './palette-sync'

type Action =
  | { type: 'project'; project: SyncProject }
  | { type: 'remote'; remote: Remote }
  | { type: 'enable'; target: Target }
  | { type: 'disable' }
  | { type: 'retry'; sha: string }

export type BackupChange = Extract<Action, { type: 'enable' | 'disable' | 'retry' }>
export type BackupRow = { label: string; detail: string; action: Action }
export type BackupSelection = { project: SyncProject; info: BackupInfo; remote?: Remote }

export function backupProjects(projects: SyncProject[], order: Map<string, number>) {
  return projects
    .filter((project) => !project.temporary)
    .sort(
      (a, b) =>
        (order.get(a.projectId) ?? order.size) - (order.get(b.projectId) ?? order.size) ||
        (b.createdAt ?? 0) - (a.createdAt ?? 0),
    )
}

function confirmed(info: BackupInfo) {
  const target = info.state?.target
  return (
    target &&
    info.qaBranch === target.qaBranch &&
    info.remotes.some(
      (remote) => remote.name === target.remote.name && remote.fingerprint === target.remote.fingerprint,
    )
  )
}

function remoteRows(info: BackupInfo, locale: DesktopLocale) {
  const rows: BackupRow[] = []
  const state = info.state
  if (state) {
    const { target, pending } = state
    const destination = target.remote.name + '/' + target.branch
    const remote = info.remotes.find((item) => item.name === target.remote.name)
    const valid = confirmed(info)
    const last = desktopText(locale, 'command_palette.backup_last', {
      sha: state.lastBackedUp?.slice(0, 8) ?? desktopText(locale, 'command_palette.backup_no_commit'),
    })
    if (remote)
      rows.push({
        label: desktopText(locale, 'command_palette.backup_edit', { target: destination }),
        detail:
          info.qaBranch +
          ' → ' +
          destination +
          ' · ' +
          (valid ? last : desktopText(locale, 'command_palette.backup_reconfirm')),
        action: { type: 'remote', remote },
      })
    if (valid && pending)
      rows.push({
        label: desktopText(locale, 'command_palette.backup_retry', { sha: pending.sha.slice(0, 8) }),
        detail:
          (pending.error ?? desktopText(locale, 'command_palette.backup_unfinished')) + ' · ' + last,
        action: { type: 'retry', sha: pending.sha },
      })
    rows.push({
      label: desktopText(locale, 'command_palette.backup_disable'),
      detail: target.qaBranch + ' → ' + destination,
      action: { type: 'disable' },
    })
  }
  for (const remote of info.remotes) {
    if (remote.name !== state?.target.remote.name)
      rows.push({ label: remote.name, detail: remote.destination, action: { type: 'remote', remote } })
  }
  return rows
}

export function backupRows(
  projects: SyncProject[],
  selection: BackupSelection | undefined,
  query: string,
  locale: DesktopLocale,
  home: string | null,
): BackupRow[] {
  const text = query.trim()
  if (selection?.remote) {
    const { info, remote } = selection
    const saved = info.state?.target
    const branch =
      text || (saved?.remote.name === remote.name ? saved.branch : 'backup/' + info.qaBranch)
    return [
      {
        label: desktopText(locale, 'command_palette.backup_review', {
          target: remote.name + '/' + branch,
        }),
        detail: remote.destination,
        action: { type: 'enable', target: { qaBranch: info.qaBranch, remote, branch } },
      },
    ]
  }
  const rows: BackupRow[] = selection
    ? remoteRows(selection.info, locale)
    : projects.map((project) => ({
        label: project.name,
        detail: [abbreviateHomePath(project.cwd, project.remote ? null : home), project.host]
          .filter(Boolean)
          .join(' · '),
        action: { type: 'project', project },
      }))
  if (!text) return rows
  return rows
    .flatMap((row) => {
      const score = fuzzyScore(text, row.label + ' ' + row.detail)
      return score == null ? [] : [{ row, score }]
    })
    .sort((a, b) => b.score - a.score)
    .map((item) => item.row)
}

export function backupConfirmation(project: SyncProject, target: Target, locale: DesktopLocale) {
  const name = target.remote.name + '/' + target.branch
  return {
    title: desktopText(locale, 'command_palette.backup_confirm', { target: name }),
    detail: desktopText(locale, 'command_palette.backup_confirm_detail', {
      project: project.name,
      source: target.qaBranch,
      target: name,
      repository: target.remote.destination,
    }),
  }
}

export async function inspectBackup(project: SyncProject, locale: DesktopLocale) {
  const disconnected = desktopText(locale, 'errors.daemon_disconnected')
  if (!project.current()) throw new Error(disconnected)
  const response = await project.client.request({
    type: 'inspectMergeSubmitBackup',
    projectId: project.remote?.projectId ?? project.projectId,
  })
  if (!project.current()) throw new Error(disconnected)
  if (response.type !== 'mergeSubmitBackupProject')
    throw new Error(desktopText(locale, 'command_palette.backup_unavailable'))
  return response.project
}

// Retry and disable accept only a project ID on the wire. Re-read before
// dispatch so a stale palette cannot act on a replacement target or attempt.
export async function changeBackup(
  selection: BackupSelection,
  action: BackupChange,
  locale: DesktopLocale,
  active: () => boolean,
) {
  const { project, info } = selection
  const latest = await inspectBackup(project, locale)
  if (!active()) return
  if (!project.current()) throw new Error(desktopText(locale, 'errors.daemon_disconnected'))
  const before = info.state?.target
  const after = latest.state?.target
  if (
    before?.branch !== after?.branch ||
    before?.qaBranch !== after?.qaBranch ||
    before?.remote.name !== after?.remote.name ||
    before?.remote.fingerprint !== after?.remote.fingerprint ||
    (action.type === 'retry' && (!confirmed(latest) || latest.state?.pending?.sha !== action.sha)) ||
    (action.type === 'disable' && !after) ||
    (action.type === 'enable' &&
      (action.target.qaBranch !== latest.qaBranch ||
        !latest.remotes.some(
          (remote) =>
            remote.name === action.target.remote.name &&
            remote.fingerprint === action.target.remote.fingerprint,
        )))
  ) {
    return { message: desktopText(locale, 'command_palette.backup_reconfirm'), info: latest }
  }
  const projectId = project.remote?.projectId ?? project.projectId
  const response = await project.client.request(
    action.type === 'retry'
      ? { type: 'retryMergeSubmitBackup', projectId }
      : {
          type: 'configureMergeSubmitBackup',
          projectId,
          target: action.type === 'disable' ? null : action.target,
        },
  )
  if (!active()) return
  if (!project.current()) throw new Error(desktopText(locale, 'errors.daemon_disconnected'))
  if (action.type === 'retry' && response.type === 'mergeSubmitBackupRetried') {
    return {
      message:
        response.backup.status === 'failed'
          ? response.backup.error
          : desktopText(locale, 'command_palette.backup_complete', { sha: response.sha.slice(0, 8) }),
    }
  }
  if (action.type !== 'retry' && response.type === 'ack')
    return {
      message: desktopText(
        locale,
        action.type === 'disable' ? 'command_palette.backup_disabled' : 'command_palette.backup_enabled',
      ),
    }
  throw new Error(desktopText(locale, 'command_palette.backup_unavailable'))
}
