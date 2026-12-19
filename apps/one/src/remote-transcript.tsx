import type { AgentSession, PendingPermission, PendingUserInput } from '@waku/client'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useRef, useSyncExternalStore } from 'react'
import { PermissionCard, UserInputCard } from './attention-card'
import type { LiveTranscript } from './live-transcript'
import type { RemoteWorkspace } from './remote-workspace'
import type { SavedTranscript } from './transcript-data'
import type { TranscriptPosition } from './transcript-position'
import { TranscriptView } from './transcript-view'
import styles from './desktop-home.style'

export function useRemoteSelection(workspace: RemoteWorkspace | null) {
  const state = workspace?.catalogs.selection.state
  return useSyncExternalStore(
    (change) => (state ? subscribe(state, change) : () => {}),
    () => !!state?.sessionId,
  )
}

export function RemoteTranscript({ workspace }: { workspace: RemoteWorkspace }) {
  const { selection } = workspace.catalogs
  const { hostId, sessionId, offline } = useSnapshot(selection.state)
  const store = selection.transcript
  const transcript = useSnapshot(store)
  const runtime = useSnapshot(selection.live)
  const live = runtime.taskId === sessionId ? (runtime.live as LiveTranscript | null) : null
  const paging = live ? selection.live : store
  const data: SavedTranscript | null = live
    ? { kind: 'window', window: live.window }
    : transcript.taskId === sessionId
      ? (transcript.data as SavedTranscript | null)
      : null
  const hosts = useSnapshot(workspace.remotes.state).hosts
  const positions = useRef(new WeakMap<object, Map<string, TranscriptPosition>>())
  if (!hostId || !sessionId) return null
  const host = hosts[hostId]
  const catalog = host?.catalog
  const task =
    catalog && 'type' in catalog ? catalog.sessions.find((item) => item.id === sessionId) : null
  const identity = workspace.remotes.identityFor(hostId)
  if (!task || !identity) return null
  const client = workspace.remotes.clientFor(hostId)
  const key = JSON.stringify([hostId, sessionId])
  const attention =
    runtime.runtimeId && client && !offline
      ? selection.attention(hostId, sessionId, runtime.runtimeId)
      : null
  const input = runtime.userInput as PendingUserInput | null
  const permission = (runtime.permission ?? runtime.daemonRequest) as PendingPermission | null
  const requestKey = JSON.stringify([
    hostId,
    sessionId,
    runtime.runtimeId,
    input?.requestId ?? permission?.requestId,
  ])
  const title = task.title.trim()
  const rewindDisabled = {
    rewindReplacementRecorded: false,
    onBeginRewind() {},
    onCancelRewind() {},
    onChangeRewind() {},
    onSubmitRewind() {},
    onClearRewind() {},
    onRestoreRewind() {},
  }
  return (
    <>
      <header className="task-header">
        {title && title !== 'New task' ? title : task.auto_title?.trim() || 'New Task'}
      </header>
      <div className={styles.taskBody}>
        {offline || !client ? (
          <button
            type="button"
            className="retry-button"
            onClick={() => void workspace.catalogs.reconnectHost(hostId).catch(() => {})}
          >
            {host?.needsAuth ? 'Password required' : 'Offline'}
          </button>
        ) : data ? (
          <TranscriptView
            key={key}
            {...rewindDisabled}
            client={client}
            task={task as AgentSession}
            data={data}
            live={live ?? undefined}
            forking={false}
            refreshing={transcript.loading}
            loadingEarlier={live ? runtime.loadingEarlier : transcript.loadingEarlier}
            loadingPayload={live ? runtime.loadingPayload : transcript.loadingPayload}
            error={runtime.error ?? transcript.error}
            onRetry={() =>
              runtime.error
                ? void selection.live.open(client, task as AgentSession)
                : void store.retry(client)
            }
            onEarlier={() => void paging.earlier(client)}
            onMoreMessage={(id) => void paging.moreMessage(client, id)}
            onMoreActivity={(id, field) => void paging.moreActivity(client, id, field)}
            initialPosition={positions.current.get(identity)?.get(sessionId)}
            onSavePosition={(position) => {
              const saved = positions.current.get(identity) ?? new Map<string, TranscriptPosition>()
              saved.set(sessionId, position)
              if (saved.size > 8) saved.delete(saved.keys().next().value!)
              positions.current.set(identity, saved)
            }}
          />
        ) : transcript.error ? (
          <button type="button" className="retry-button" onClick={() => void store.retry(client)}>
            Retry
          </button>
        ) : (
          <div role="status">Loading…</div>
        )}
        {attention &&
          (input ? (
            <UserInputCard
              key={requestKey}
              input={input}
              draftKey={requestKey}
              drafts={attention.drafts}
              onSubmit={attention.respondUserInput}
              supportsActions={
                runtime.supportsUserInputActions || input.requestId.startsWith('agent-ask-')
              }
              onClarify={attention.clarifyUserInput}
              onDismiss={attention.dismissUserInput}
            />
          ) : (
            permission && (
              <PermissionCard
                key={requestKey}
                permission={permission}
                onRespond={attention.respondPermission}
              />
            )
          ))}
      </div>
    </>
  )
}
