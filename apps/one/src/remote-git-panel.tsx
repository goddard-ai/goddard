import type { ReactNode } from 'react'
import type { GitRecoveryPanel } from './task-panel'
import { useTaskPanelHandoff, WaitingTaskPanel } from './task-panel-focus'
import type { TaskReviewRequest } from './workspace-review-data'
import { DesktopSidePanel } from './desktop-side-panel'
import type { AgentSession } from '@waku/client'
import { useSnapshot } from 'onyxia/valtio'
import { saveResolutionDraft } from './git-sync'
import { GitPanel } from './git-panel'
import { remoteDraftStore } from './remote-composer'
import { remoteFinderEditorOwner, type RemoteFileRequest } from './remote-file-finder'
import { remoteCheckoutCurrent, remoteGitPanelKey, remoteGitTarget } from './remote-git'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { useRemoteTreeScope } from './workspace-tree-persistence'
import { useRemoteGitOwner } from './remote-git-owner'
import styles from './git-panel.style'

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
  const current = (expectedBase?: string) => {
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
      remoteCheckoutCurrent(target, remoteGitTarget(hostId, row, live.catalog.projects), expectedBase)
    )
  }
  return { hostId, task, client, identity, current, target, projects: catalog.projects }
}

export function RemoteGitPanel({
  checkoutHeader,
  projectName,
  workspace,
  onClose,
  onFocus,
  onBackgroundWarning,
  openFile,
  rightPanel,
  initialFiles,
  recoveryOnly,
  reviewRequest,
  onReviewConsumed,
  onFileOpenConsumed,
}: {
  checkoutHeader: ReactNode
  workspace: RemoteWorkspace
  projectName: (id: string, hostId: string) => string | undefined
  onClose: () => void
  onFocus: () => void
  onBackgroundWarning: (message: string) => void
  openFile?: RemoteFileRequest | null
  rightPanel: boolean
  initialFiles?: boolean
  recoveryOnly?: GitRecoveryPanel
  reviewRequest?: TaskReviewRequest | null
  onReviewConsumed?: (id: string) => void
  onFileOpenConsumed?: (id: string) => void
}) {
  const git = useRemoteGit(workspace)
  const scope = useRemoteTreeScope(workspace.remotes, git?.hostId ?? null, git?.identity ?? null)
  const checkout = git ? JSON.stringify([git.target.daemon, git.target.cwd]) : null
  const owner = useRemoteGitOwner(checkout, scope)
  const waiting = owner.state !== 'ready' || !owner.current()
  const focusScope = git ? JSON.stringify([checkout, git.task.id, treeOwner(git.identity)]) : null
  const focus = useTaskPanelHandoff(focusScope, waiting)
  if (!git || !focusScope) return null
  const { hostId, task, client, target } = git
  if (waiting)
    return (
      <WaitingTaskPanel focus={focus} scope={focusScope}>
        <DesktopSidePanel
          surface={rightPanel ? 'review' : 'git'}
          aria-label="Git"
          tabIndex={-1}
          className={rightPanel ? styles.reviewPanel : checkoutHeader ? styles.splitPanel : styles.panel}
        >
          {checkoutHeader ?? <div className={styles.header}>
            <strong>{rightPanel ? 'Review' : 'Git'}</strong>
            <button type="button" onClick={onClose}>
              Close
            </button>
          </div>}
          <p role="status">
            {owner.state === 'legacy'
              ? 'A pending Git operation was saved before remote identity was recorded. Confirm this is the original remote before reviewing it.'
              : owner.state === 'other'
                ? 'A pending Git operation belongs to a different remote. Reconnect that remote to review it.'
                : owner.state === 'switchable'
                  ? 'This checkout was previously used with a different remote. Confirm this remote before using Git.'
                  : owner.state === 'unavailable'
                    ? 'Remote Git recovery storage is unavailable.'
                    : 'Preparing remote Git recovery…'}
          </p>
          {(owner.state === 'legacy' || owner.state === 'switchable') && (
            <button type="button" onClick={owner.adoptLegacy}>
              Use this remote for Git recovery
            </button>
          )}
        </DesktopSidePanel>
      </WaitingTaskPanel>
    )
  const current = (expectedBase?: string) => git.current(expectedBase) && owner.current()
  const checkoutRevision = remoteGitPanelKey(target, task.id)
  return (
    <GitPanel
      checkoutHeader={checkoutHeader}
      key={checkoutRevision}
      checkoutRevision={checkoutRevision}
      {...target}
      projectName={projectName(task.project_id, hostId)}
      editorOwner={remoteFinderEditorOwner(git.identity)}
      treeScope={scope}
      remoteRecoveryScope={scope ?? undefined}
      treeOwner={treeOwner(git.identity)}
      client={client}
      checkoutCurrent={current}
      task={task}
      rightPanel={rightPanel}
      initialFiles={initialFiles}
      recoveryOnly={recoveryOnly}
      reviewRequest={reviewRequest}
      onReviewConsumed={onReviewConsumed}
      openFile={
        openFile &&
        openFile.current() &&
        openFile.identity === git.identity &&
        openFile.client === client &&
        openFile.sessionId === task.id &&
        openFile.cwd === target.cwd
          ? openFile
          : null
      }
      onFileOpenConsumed={() => {
        if (openFile) onFileOpenConsumed?.(openFile.id)
      }}
      fileAnnotations={{ store: remoteDraftStore(git.identity), task, current: () => current() }}
      onBackgroundWarning={onBackgroundWarning}
      onWorkspaceChanged={() => {
        if (!current()) return
        void workspace.catalogs.selection.transcript.retry(client)
        void workspace.remotes.connect(hostId).catch(() => {})
      }}
      onResolveConflict={async (prompt, destination, recheck) => {
        if (!current(destination)) throw new Error('The selected task changed.')
        await saveResolutionDraft(remoteDraftStore(git.identity), task, prompt, recheck)
        if (current(destination)) onFocus()
      }}
      onClose={onClose}
    />
  )
}
