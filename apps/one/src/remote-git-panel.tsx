import type { AgentSession } from '@waku/client'
import { useSnapshot } from 'onyxia/valtio'
import { GitPanel } from './git-panel'
import { remoteDraftStore } from './remote-composer'
import { remoteCheckoutCurrent, remoteGitTarget } from './remote-git'
import type { RemoteWorkspace } from './remote-workspace'

export function useRemoteGit(workspace: RemoteWorkspace) {
  const { selection } = workspace.catalogs
  const { hostId, sessionId, connecting, offline } = useSnapshot(selection.state)
  const hosts = useSnapshot(workspace.remotes.state).hosts
  if (!hostId || !sessionId || connecting || offline) return null
  const host = hosts[hostId]
  const catalog = host?.catalog
  if (host?.phase !== 'connected' || !catalog || !('type' in catalog)) return null
  const task = catalog.sessions.find((item) => item.id === sessionId) as AgentSession | undefined
  const client = workspace.remotes.clientFor(hostId)
  const identity = workspace.remotes.identityFor(hostId)
  if (!task || task.archived_at != null || !client || !identity) return null
  const visiting = selection.captureVisit(hostId, sessionId, client)
  const target = remoteGitTarget(hostId, task, catalog.projects)
  if (!target || !visiting()) return null
  const current = () => {
    if (
      !visiting() ||
      workspace.remotes.identityFor(hostId) !== identity ||
      workspace.remotes.clientFor(hostId) !== client
    )
      return false
    const live = workspace.remotes.state.hosts[hostId]
    if (live?.phase !== 'connected' || !live.catalog || !('type' in live.catalog)) return false
    const row = live.catalog.sessions.find((item) => item.id === sessionId)
    return (
      !!row &&
      row.archived_at == null &&
      remoteCheckoutCurrent(target, remoteGitTarget(hostId, row, live.catalog.projects))
    )
  }
  return { hostId, task, client, identity, current, target, projects: catalog.projects }
}

export function RemoteGitPanel({
  workspace,
  onClose,
  onFocus,
}: {
  workspace: RemoteWorkspace
  onClose: () => void
  onFocus: () => void
}) {
  const git = useRemoteGit(workspace)
  if (!git) return null
  const { hostId, task, client, identity, current, target } = git
  return (
    <GitPanel
      key={JSON.stringify([
        target.daemon,
        task.id,
        target.projectPath,
        target.linked,
        target.cwd,
        target.base,
      ])}
      {...target}
      client={client}
      checkoutCurrent={current}
      task={task}
      onWorkspaceChanged={() => {
        if (!current()) return
        void workspace.catalogs.selection.transcript.retry(client)
        void workspace.remotes.connect(hostId).catch(() => {})
      }}
      onResolveConflict={async (prompt) => {
        if (!current()) throw new Error('The selected task changed.')
        const drafts = remoteDraftStore(identity)
        const existing = drafts.drafts[task.id]?.draft.text ?? ''
        drafts.edit(task, existing ? `${existing}\n\n${prompt}` : prompt)
        await drafts.save(task)
        if (current()) onFocus()
      }}
      onClose={onClose}
    />
  )
}
