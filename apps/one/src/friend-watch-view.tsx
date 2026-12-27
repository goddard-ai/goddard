import { createContext, useContext, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { WakuClient, IncomingShareInfo, SharedSessionSummary } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { watchLabel, watchSession, type WatchTarget, type WatchSnapshot } from './friend-watch'
import { TranscriptView } from './transcript-view'
import controls from './friend-settings-page.style'
import styles from './friend-watch-view.style'

export const WatchActions = createContext<{
  target?: WatchTarget
  open(target: WatchTarget): void
} | null>(null)
const Button = createButton(() => controls.button)
const Session = createButton(() => styles.session)
const Stop = createButton(() => styles.stop)

export function SharedSessions({
  client,
  share,
  peerName,
}: {
  client: WakuClient
  share: IncomingShareInfo
  peerName: string
}) {
  const actions = useContext(WatchActions)
  const [rows, setRows] = useState<SharedSessionSummary[] | null>()
  const [loading, setLoading] = useState(false)
  const request = useRef(0)
  useLayoutEffect(
    () => () => {
      request.current++
    },
    [client],
  )
  const { peerId: nodeId, originUrl } = share
  async function load() {
    const visit = ++request.current
    setLoading(true)
    try {
      const reply = await client.request({ type: 'getFriendSessions', nodeId, originUrl })
      if (visit === request.current)
        setRows(reply.type === 'friendSessions' ? reply.sessions : null)
    } catch {
      if (visit === request.current) setRows(null)
    } finally {
      if (visit === request.current) setLoading(false)
    }
  }
  if (!actions || !share.shareSessions) return null
  if (loading) return <div className={styles.hint}>Loading sessions…</div>
  if (!rows)
    return (
      <Button type="button" onClick={() => void load()}>
        {rows === null ? 'Could not load sessions — Retry' : 'Sessions'}
      </Button>
    )
  if (!rows.length) return <div className={styles.hint}>No sessions yet.</div>
  return (
    <>
      {rows.map((row) => {
        const watched =
          actions.target?.sessionId === row.sessionId &&
          actions.target.nodeId === nodeId &&
          actions.target.originUrl === originUrl
        return (
          <Session
            type="button"
            key={row.sessionId}
            onClick={() => actions.open({ nodeId, originUrl, peerName, sessionId: row.sessionId })}
          >
            <span className={styles.label}>{row.title || row.autoTitle || 'Untitled session'}</span>
            <span className={styles.status}>
              {watched
                ? 'watching'
                : row.status === 'idle' || row.status === 'failed'
                  ? 'Watch'
                  : 'running'}
            </span>
          </Session>
        )
      })}
    </>
  )
}

const noop = () => {}
export function FriendWatchView({
  client,
  target,
  visible,
  stop,
}: {
  client: WakuClient
  target: WatchTarget
  visible: boolean
  stop(): void
}) {
  const [snapshot, setSnapshot] = useState<WatchSnapshot>()
  const [failed, setFailed] = useState(false)
  useLayoutEffect(
    () => watchSession(client, target, setSnapshot, () => setFailed(true)),
    [client, target],
  )
  const task = snapshot?.session
  const data = useMemo(() => (task ? { kind: 'legacy' as const, session: task } : null), [task])
  if (!visible) return null
  return (
    <div className="main-panel">
      <header className="task-header">
        {task?.title || task?.auto_title || 'Untitled session'}
      </header>
      <div className={styles.banner}>
        <span role="status" className={styles.label}>
          {failed
            ? 'Could not open the shared session.'
            : watchLabel(target.peerName, snapshot?.closed)}
        </span>
        <Stop type="button" onClick={stop}>
          Stop watching
        </Stop>
      </div>
      {task && data ? (
        <TranscriptView
          client={null}
          task={task}
          data={data}
          disablePaging
          loadingEarlier={false}
          refreshing={false}
          loadingPayload={null}
          error={null}
          forking={false}
          onEarlier={noop}
          onRetry={noop}
          onMoreMessage={noop}
          onMoreActivity={noop}
          onSavePosition={noop}
          onBeginRewind={noop}
          onChangeRewind={noop}
          onCancelRewind={noop}
          onSubmitRewind={noop}
          rewindReplacementRecorded={false}
          onClearRewind={noop}
          onRestoreRewind={noop}
        />
      ) : (
        !failed && <div role="status">Loading sessions…</div>
      )}
    </div>
  )
}
