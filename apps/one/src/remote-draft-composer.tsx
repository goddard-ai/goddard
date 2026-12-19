import { useState, useRef } from 'react'
import { useSnapshot } from 'onyxia/valtio'
import {
  browserComposerPreferenceStorage,
  readComposerPreferences,
  type AgentSession,
  type WakuClient,
} from '@waku/client'
import { Composer } from './composer'
import { ModelOptions } from './model-options'
import { NewTaskOptions } from './new-task-options'
import { pickMacAttachments } from './attachment-picker.macos'
import { renameDraft } from './rename-submission'
import { newTask } from './new-task'
import { startRemoteTask } from './remote-new-task'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'
import type { RemoteWorkspace } from './remote-workspace'
import type { DraftDirectory } from './saved-drafts'
import styles from './desktop-home.style'

export function RemoteDraftComposer({
  workspace,
  hostId,
  identity,
  projectId,
  path,
  directory,
  client,
  focus,
  onLand,
}: {
  workspace: RemoteWorkspace
  hostId: string
  identity: object
  projectId: string
  path: string
  directory: DraftDirectory
  client: WakuClient | null
  focus?: number
  onLand: (task: AgentSession, client: WakuClient) => void
}) {
  const { selection } = workspace.catalogs
  const owner = JSON.stringify(['remote', hostId])
  const store = remoteDraftStore(identity)
  const [draft, setDraft] = useState(() => {
    const prefs = readComposerPreferences(browserComposerPreferenceStorage(), owner)
    return {
      ...newTask(projectId, prefs.lastProvider),
      model: prefs.lastModel,
      reasoning_effort: prefs.lastReasoningEffort,
      service_tier: prefs.lastServiceTier,
      context_window: prefs.lastContextWindow,
    } as AgentSession
  })
  const [notice, setNotice] = useState('')
  const claimed = useRef(false)
  const busy = !!useSnapshot(store).sending[draft.id] || claimed.current
  const visit = selection.captureDraft()
  const current = () =>
    visit() &&
    workspace.remotes.identityFor(hostId) === identity &&
    workspace.remotes.clientFor(hostId) === client
  async function reveal() {
    if (!current()) return
    await workspace.remotes.connect(hostId)
    if (
      current() &&
      !(await selection.select({ hostId, identity, projectId, sessionId: draft.id }))
    )
      throw new Error('Refresh the remote project to open the task.')
  }
  return (
    <>
      <header className="task-header">{draft.title}</header>
      <div className={styles.taskBody}>
        <div className={styles.taskBody} />
        {notice && <div role="alert">{notice}</div>}
        <NewTaskOptions
          draftTask={draft}
          connectedClient={client}
          disabled={busy || !client}
          projectPath={path}
          setDraftTask={(change) =>
            setDraft((previous) =>
              typeof change === 'function' ? (change(previous) ?? previous) : change,
            )
          }
        />
        {client && (
          <ModelOptions
            client={client}
            task={draft}
            disabled={busy}
            onChange={async (patch) => setDraft((previous) => ({ ...previous, ...patch }))}
          />
        )}
        <Composer
          task={draft}
          store={store}
          draftOwner={owner}
          draftDirectory={directory}
          draftProjectId={projectId}
          compact={null}
          client={client}
          focusRequest={focus ?? 0}
          onLand={onLand}
          onRename={async (title) => {
            if (busy) throw new Error('The task has already started.')
            setDraft(renameDraft(draft, title))
          }}
          {...remoteComposerActions(
            client,
            current,
            async () => {},
            () => {},
            pickMacAttachments,
          )}
          send={async (task, text, attachments, _steer, annotations) => {
            if (!client || !current()) throw new Error('The remote connection changed.')
            if (claimed.current) throw new Error('Check the remote task before sending again.')
            try {
              await startRemoteTask(
                client,
                current,
                task,
                path,
                text,
                attachments,
                annotations,
                () => {
                  claimed.current = true
                },
              )
            } catch (error) {
              if (claimed.current) {
                setNotice('Check the remote task before sending again.')
                void workspace.remotes.connect(hostId).catch(() => {})
              }
              throw error
            }
            // The prompt was acknowledged. A catalog refresh failure must never invite a resend.
            void reveal().catch(() => setNotice('Message sent. Reconnect to open the task.'))
          }}
        />
      </div>
    </>
  )
}
