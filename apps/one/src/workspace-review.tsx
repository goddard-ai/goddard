import { ReviewLinks } from './git-review-links'
import type { ReviewedPatch } from './git-reviewed-patch'
import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { ReviewFiles } from './review-files'
import {
  readWorkspaceReview,
  readLatestReviewTurn,
  readSelectedFileReview,
  sameReviewSource,
  splitReviewPatch,
  type LastTurnReviewSource,
  type ReviewFile,
  type ReviewTarget,
  type WorkspaceReviewSource,
} from './workspace-review-data'
import styles from './workspace-review.style'

export function WorkspaceReview({
  local,
  client,
  cwd,
  taskId,
  target,
  revision,
  onReviewed,
  onClose,
}: {
  local: boolean
  client: WakuClient
  cwd: string
  taskId: string
  target?: ReviewTarget | null
  onReviewed: (patch: ReviewedPatch) => void
  revision: number
  onClose: () => void
}) {
  const [source, setSource] = useState<WorkspaceReviewSource>(() => target?.source ?? 'uncommitted')
  const [routeTarget, setRouteTarget] = useState(target)
  const [data, setData] = useState<{
    client: WakuClient
    cwd: string
    source: WorkspaceReviewSource
    reviewed: ReviewedPatch
    files: ReviewFile[]
    completeContext: boolean
    notice?: string
  } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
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
    setLoading(true)
    setError(null)
    void (async () => {
      try {
        const response = await readWorkspaceReview(client, cwd, source)
        const files = await splitReviewPatch(response.patch, () => active)
        if (active && files) {
          setData({
            client,
            cwd,
            source,
            files,
            reviewed: { data: response },
            completeContext: response.completeContext,
          })
        }
      } catch (cause) {
        if (!active) return
        const reason = cause instanceof Error ? cause.message : 'Could not load review changes.'
        if (routeTarget && source === routeTarget.source) {
          try {
            const data = await readSelectedFileReview(client, cwd, routeTarget)
            const sections = await splitReviewPatch(data.patch, () => active)
            if (!active || !sections) return
            if (active)
              setData({
                client,
                cwd,
                source,
                reviewed: { data, file: routeTarget },
                files:
                  sections.length === 1 ? [{ ...sections[0]!, label: routeTarget.path }] : sections,
                completeContext: data.completeContext,
                notice: `Full review unavailable: ${reason} Showing the selected file only.`,
              })
          } catch (fallback) {
            if (active)
              setError(
                `${reason} ${fallback instanceof Error ? fallback.message : 'Could not load the selected file diff.'}`,
              )
          }
        } else setError(reason)
      } finally {
        if (active) setLoading(false)
      }
    })()
    return () => {
      active = false
    }
  }, [client, cwd, source, revision, routeTarget])
  const current =
    data && data.client === client && data.cwd === cwd && sameReviewSource(data.source, source)
      ? data
      : null
  useEffect(() => {
    if (current) onReviewed(current.reviewed)
  }, [current, onReviewed])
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
              if (value !== routeTarget?.source) setRouteTarget(null)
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
      {loading && <p role="status">{current ? 'Refreshing changes…' : 'Loading changes…'}</p>}
      {current && !current.completeContext && (
        <p className={styles.notice}>Some unchanged context is unavailable.</p>
      )}
      {current?.notice && <p role="status">{current.notice}</p>}
      {current && (
        <ReviewLinks key={JSON.stringify(source)} client={client} cwd={cwd} local={local}>
          <ReviewFiles
            files={current.files}
            completeContext={current.completeContext}
            initialPath={source === routeTarget?.source ? routeTarget.path : null}
          />
        </ReviewLinks>
      )}
    </section>
  )
}
