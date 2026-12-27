import type { AgentSession, SyncAlertInfo, WakuClient, readComposerPreferences } from '@waku/client'
import { activateNewTask, newTask, prepareNewTask } from './new-task'
import { sendRemotePrompt } from './send-prompt'

export type ResolveSyncAlert = (alert: SyncAlertInfo, current: () => boolean) => Promise<void>

export function matchesSyncAlert(alert: SyncAlertInfo, query: string) {
  const label = (alert.peerName + ' · ' + alert.branch).toLowerCase()
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .every((term) => label.includes(term))
}

export function syncNotices(previous: Set<string>, alerts: SyncAlertInfo[]) {
  return alerts
    .filter((a) => !previous.has(a.id))
    .map((a) =>
      a.kind === 'conflict'
        ? 'Sync conflict on ' + a.branch + ' — review it in Settings → Friends'
        : 'Sync skipped on ' + a.branch + ' — uncommitted changes',
    )
}

export function alertKey(a: SyncAlertInfo) {
  return JSON.stringify([
    a.id,
    a.peerName,
    a.linkId,
    a.atMs,
    a.kind,
    a.repoPath,
    a.worktreePath,
    a.tempWorktree,
    a.branch,
    a.inProgress,
    a.files,
  ])
}

export function syncAlertText(a: SyncAlertInfo) {
  const integration = a.inProgress === 'merge' ? 'merge' : 'rebase'
  if (a.kind !== 'conflict')
    return {
      title: 'Sync skipped on ' + a.branch,
      hint: 'Uncommitted changes in ' + a.worktreePath + ' — sync left the checkout alone.',
    }
  return {
    title: 'Sync conflict on ' + a.branch,
    hint:
      a.files.length +
      ' conflicted files — the ' +
      integration +
      ' is stopped in ' +
      a.worktreePath +
      '.',
  }
}

export function resolutionDraft(
  alert: SyncAlertInfo,
  projectId: string,
  prefs: ReturnType<typeof readComposerPreferences>,
) {
  if (alert.kind !== 'conflict') throw new Error('This sync did not stop with a conflict.')
  const integration = alert.inProgress === 'merge' ? 'merge' : 'rebase'
  const files = alert.files.map((file) => `- ${file}`).join('\n')
  const prompt = `Automatic sync stopped a ${integration} on \`${alert.branch}\` in the checkout at ${alert.worktreePath}. Resolve the conflicts and run \`git ${integration} --continue\` to finish.\n\nConflicted files:\n${files}`
  const draft = newTask(projectId, prefs.lastProvider)
  if (!alert.tempWorktree && alert.repoPath !== alert.worktreePath) {
    draft.workspace = {
      kind: 'worktree',
      path: alert.worktreePath,
      name: alert.worktreePath.split('/').filter(Boolean).at(-1) ?? '',
      branch: alert.branch,
      baseBranch: null,
      adoptedBy: null,
      borrowed: false,
    }
  }
  return prepareNewTask(
    {
      ...draft,
      model: prefs.lastModel,
      reasoning_effort: prefs.lastReasoningEffort,
      service_tier: prefs.lastServiceTier,
      context_window: prefs.lastContextWindow,
    },
    prompt,
  )
}

export async function startFriendResolution(
  client: WakuClient,
  alert: SyncAlertInfo,
  prefs: ReturnType<typeof readComposerPreferences>,
  current: () => boolean,
  saved: (task: AgentSession) => void,
) {
  function check() {
    if (!client.connected || !current())
      throw new Error('The sync conflict changed. Check Friends again.')
  }
  async function recheck() {
    check()
    const result = await client.request({ type: 'getFriends' })
    check()
    if (
      result.type !== 'friends' ||
      !result.state.syncAlerts.some((row) => alertKey(row) === alertKey(alert))
    )
      throw new Error('The sync conflict is no longer current.')
  }
  check()
  const catalog = await client.request({ type: 'loadTaskState' })
  const project =
    catalog.type === 'taskState' &&
    catalog.projects.find((p) => p.path === alert.repoPath && p.kind !== 'friends')
  if (!project) throw new Error('The sync project could not be found.')
  const prepared = resolutionDraft(alert, project.id, prefs)
  await recheck()
  await activateNewTask(client, prepared)
  saved(prepared.task)
  check()
  await sendRemotePrompt(client, prepared.task, prepared.text, recheck, [], undefined, check, {
    ...prepared,
    expectedProjectPath: project.path,
  })
}
