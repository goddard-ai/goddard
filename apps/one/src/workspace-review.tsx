import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { GitFileDiff } from './git-file-diff'
import {
  readWorkspaceReview,
  readLatestReviewTurn,
  sameReviewSource,
  splitReviewPatch,
  type LastTurnReviewSource,
  type ReviewFile,
  type WorkspaceReviewSource,
} from './workspace-review-data'
import styles from './workspace-review.style'

export function WorkspaceReview({
  client,
  cwd,
  taskId,
  revision,
  onClose,
}: {
  client: WakuClient
  cwd: string
  taskId: string
  revision: number
  onClose: () => void
}) {
  const [source, setSource] = useState<WorkspaceReviewSource>('uncommitted')
  const [data, setData] = useState<{
    source: WorkspaceReviewSource
    files: ReviewFile[]
    completeContext: boolean
  } | null>(null)
  const [selected, setSelected] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [lastTurn, setLastTurn] = useState<LastTurnReviewSource | null>(null)
  const [turnError, setTurnError] = useState<string | null>(null)
  const [turnRetry, setTurnRetry] = useState(0)
  useEffect(() => {
    let active = true
    setLastTurn(null)
    setTurnError(null)
    void readLatestReviewTurn(client, taskId).then(
      (turn) => {
        if (active) setLastTurn(turn)
      },
      (cause) => {
        if (active)
          setTurnError(cause instanceof Error ? cause.message : 'Could not load task checkpoints.')
      },
    )
    return () => {
      active = false
    }
  }, [client, taskId, revision, turnRetry])
  useEffect(() => {
    let active = true
    setData(null)
    setError(null)
    void (async () => {
      try {
        const response = await readWorkspaceReview(client, cwd, source)
        const files = await splitReviewPatch(response.patch, () => active)
        if (active && files) {
          setData({ source, files, completeContext: response.completeContext })
          setSelected(0)
        }
      } catch (cause) {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not load review changes.')
      }
    })()
    return () => {
      active = false
    }
  }, [client, cwd, source, revision])
  const current = data && sameReviewSource(data.source, source) ? data : null
  const file = current?.files[selected]
  const pinned = typeof source !== 'string' && (!lastTurn || !sameReviewSource(source, lastTurn))
  const sourceValue = typeof source === 'string' ? source : pinned ? 'pinnedTurn' : 'lastTurn'
  return (
    <section className={styles.panel} aria-label="Review changes">
      <div className={styles.toolbar}>
        <label>
          Review{' '}
          <select
            aria-label="Review source"
            value={sourceValue}
            onChange={(event) => {
              const value = event.target.value
              if (value === 'lastTurn') {
                if (lastTurn) setSource(lastTurn)
              } else if (value !== 'pinnedTurn') setSource(value as WorkspaceReviewSource)
            }}
          >
            {pinned && typeof source !== 'string' && (
              <option value="pinnedTurn">Turn {source.lastTurn.turn_count}</option>
            )}
            <option value="lastTurn" disabled={!lastTurn}>
              Last turn
            </option>
            <option value="uncommitted">Uncommitted</option>
            <option value="unstaged">Unstaged</option>
            <option value="staged">Staged</option>
            <option value="committed">Committed</option>
            <option value="branch">Branch</option>
          </select>
        </label>
        <button type="button" onClick={onClose}>
          Close
        </button>
      </div>
      {turnError && (
        <p role="alert">
          {turnError}{' '}
          <button type="button" onClick={() => setTurnRetry((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      {!current && !error && <p role="status">Loading changes…</p>}
      {current && !current.completeContext && (
        <p className={styles.notice}>Some unchanged context is unavailable.</p>
      )}
      {current && !current.files.length && <p>No changes.</p>}
      {current && current.files.length > 0 && (
        <div className={styles.files} aria-label="Changed files">
          {current.files.map((item, index) => (
            <button
              key={index}
              type="button"
              className={styles.row}
              aria-current={selected === index ? 'true' : undefined}
              onClick={() => setSelected(index)}
            >
              {item.label}
            </button>
          ))}
        </div>
      )}
      {file && (
        <GitFileDiff
          key={`${JSON.stringify(source)}:${selected}`}
          path={file.label}
          patch={file.patch}
        />
      )}
    </section>
  )
}
