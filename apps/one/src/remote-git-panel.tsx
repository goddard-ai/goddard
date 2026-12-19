import type { AgentSession } from '@waku/client'
import { useSnapshot } from 'onyxia/valtio'
import { GitPanel } from './git-panel'
import { remoteDraftStore } from './remote-composer'
import { remoteCheckoutCurrent, remoteGitPanelKey, remoteGitTarget } from './remote-git'
import type { RemoteWorkspace } from './remote-workspace'
import { useEffect, useState } from 'react'

const treeOwners = new WeakMap<object, string>()
let nextTreeOwner = 0
function treeOwner(identity: object) {
  let owner = treeOwners.get(identity)
  if (!owner) {
    owner = `remote-tree-memory:${++nextTreeOwner}`
    treeOwners.set(identity, owner)
  }
  return owner
}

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
  const identity = git?.identity
  const scopeHostId = git?.hostId
  const [savedScope, setSavedScope] = useState<{ identity: object; scope: string } | null>(null)
  useEffect(() => {
    if (!identity || !scopeHostId) return
    let active = true
    void workspace.remotes
      .terminalScopeFor(scopeHostId, identity)
      .then((scope) => {
        if (active && scope && workspace.remotes.identityFor(scopeHostId) === identity)
          setSavedScope({ identity, scope: JSON.stringify(['remote', scope]) })
      })
      .catch(() => {})
    return () => {
      active = false
    }
  }, [workspace, scopeHostId, identity])
  if (!git) return null
  const { hostId, task, client, current, target } = git
  const scope = savedScope?.identity === git.identity ? savedScope.scope : null
  return (
    <GitPanel
      key={remoteGitPanelKey(target, task.id)}
      {...target}
      treeScope={scope}
      treeOwner={treeOwner(git.identity)}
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
        const drafts = remoteDraftStore(git.identity)
        const existing = drafts.drafts[task.id]?.draft.text ?? ''
        drafts.edit(task, existing ? `${existing}\n\n${prompt}` : prompt)
        await drafts.save(task)
        if (current()) onFocus()
      }}
      onClose={onClose}
    />
  )
}
