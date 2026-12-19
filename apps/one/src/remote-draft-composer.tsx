import { remoteFirstTurn, type PendingFirstTurn } from './remote-first-turn'
import { useState, useEffect } from 'react'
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
  const [pending, setPending] = useState<PendingFirstTurn | null | undefined>(undefined)
  const [checking, setChecking] = useState(false)
  const state = useSnapshot(store)
  const [inFlight, setInFlight] = useState(false)
  const sending = !!state.sending[draft.id] || inFlight
  const busy = sending || pending !== null || checking
  const journal = () => remoteFirstTurn(localStorage, owner, projectId, path, store)
  function reload() {
    try {
      setInFlight(journal().sending())
      setPending(journal().read())
    } catch {
      setPending(undefined)
      setNotice('Could not read remote submission recovery.')
    }
  }
  useEffect(() => {
    reload()
    try {
      return journal().observe(reload)
    } catch {
      setNotice('Could not watch remote submission recovery.')
    }
  }, [store, owner, projectId, path])
  const visit = selection.captureDraft()
  const current = () =>
    visit() &&
    workspace.remotes.identityFor(hostId) === identity &&
    workspace.remotes.clientFor(hostId) === client
  async function reveal(sessionId: string) {
    if (!current()) return
    await workspace.remotes.connect(hostId)
    if (current() && !(await selection.select({ hostId, identity, projectId, sessionId })))
      throw new Error('Refresh the remote project to open the task.')
  }
  async function recover(park: boolean) {
    if (!pending || checking || sending || !client || !current()) return
    setChecking(true)
    try {
      const recovery = journal()
      if (!park && !(await recovery.started(pending, client, current))) {
        setNotice('Provider start is unconfirmed. Check the task before sending again.')
        return
      }
      if (!current()) return
      await recovery.finish(pending, park ? 'park' : 'confirmed')
      setNotice(park ? 'Draft saved.' : 'Message delivery confirmed.')
      setDraft((previous) => ({ ...previous, id: crypto.randomUUID() }))
      if (!park) await reveal(pending.taskId)
    } catch {
      setNotice('Could not finish recovery. Check the remote task and saved drafts.')
    } finally {
      reload()
      setChecking(false)
    }
  }
  return (
    <>
      <header className="task-header">{draft.title}</header>
      <div className={styles.taskBody}>
        <div className={styles.taskBody} />
        {notice && <div role="alert">{notice}</div>}
        {pending && !sending && (
          <div role="status">
            A message may have been sent before the connection closed.
            <button
              type="button"
              className="retry-button"
              disabled={checking || !client}
              onClick={() => void recover(false)}
            >
              Check task
            </button>
            <button
              type="button"
              className="retry-button"
              disabled={checking || !client}
              onClick={() => void recover(true)}
            >
              Keep as draft
            </button>
          </div>
        )}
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
          sendBlocked={busy}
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
            const recovery = journal()
            const version = store.drafts['new:' + projectId]?.version
            if (version === undefined || pending !== null)
              throw new Error('Check the remote draft before sending.')
            let record: PendingFirstTurn | undefined
            let acknowledged = false
            try {
              await startRemoteTask(
                client,
                current,
                task,
                path,
                text,
                attachments,
                annotations,
                (ids) => {
                  record = recovery.begin(ids, version)
                  setPending(record)
                },
              )
              acknowledged = true
              await recovery.finish(record!, 'confirmed', version)
              setPending(null)
              setDraft((previous) => ({ ...previous, id: crypto.randomUUID() }))
            } catch (error) {
              if (record) {
                setNotice(
                  acknowledged
                    ? 'Message sent. Check the task before clearing the recovery copy.'
                    : 'Check the remote task before sending again.',
                )
                if (current()) void workspace.remotes.connect(hostId).catch(() => {})
              }
              throw error
            } finally {
              if (record) recovery.release(record)
              reload()
            }
            void reveal(task.id).catch(() => setNotice('Message sent. Reconnect to open the task.'))
          }}
        />
      </div>
    </>
  )
}
