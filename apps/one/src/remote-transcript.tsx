import type { AgentSession } from '@waku/client'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useRef, useSyncExternalStore } from 'react'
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
        ) : transcript.taskId === sessionId && transcript.data ? (
          <TranscriptView
            key={key}
            {...rewindDisabled}
            client={client}
            task={task as AgentSession}
            data={transcript.data as SavedTranscript}
            forking={false}
            refreshing={transcript.loading}
            loadingEarlier={transcript.loadingEarlier}
            loadingPayload={transcript.loadingPayload}
            error={transcript.error}
            onRetry={() => void store.retry(client)}
            onEarlier={() => void store.earlier(client)}
            onMoreMessage={(id) => void store.moreMessage(client, id)}
            onMoreActivity={(id, field) => void store.moreActivity(client, id, field)}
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
      </div>
    </>
  )
}
