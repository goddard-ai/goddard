import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { ReviewFiles } from './review-files'
import { readCommitReview, splitReviewPatch, type ReviewFile } from './workspace-review-data'
import styles from './git-panel.style'

type WorkspaceResult = Extract<
  Awaited<ReturnType<WakuClient['request']>>,
  { type: 'workspace' }
>['result']
type Commit = Extract<WorkspaceResult, { type: 'commits' }>['entries'][number]
const pageSize = 30

export function GitHistory({
  client,
  cwd,
  revision,
}: {
  client: WakuClient
  cwd: string
  revision: number
}) {
  const [commits, setCommits] = useState<Commit[]>([])
  const [pages, setPages] = useState(1)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [selectedCommit, setSelectedCommit] = useState<Commit | null>(null)
  const [review, setReview] = useState<{
    client: WakuClient
    cwd: string
    sha: string
    files: ReviewFile[]
    completeContext: boolean
  } | null>(null)
  const [reviewError, setReviewError] = useState<string | null>(null)

  useEffect(() => {
    setPages(1)
  }, [cwd, revision])
  useEffect(() => {
    setSelectedCommit(null)
  }, [cwd])
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'listCommits', cwd, skip: (pages - 1) * pageSize, limit: pageSize },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'commits')
          throw new Error('Could not load Git history.')
        const entries = response.result.entries
        setCommits((previous) =>
          pages === 1
            ? entries
            : [
                ...previous,
                ...entries.filter((entry) => !previous.some((item) => item.sha === entry.sha)),
              ],
        )
        setHasMore(entries.length === pageSize)
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setError(cause instanceof Error ? cause.message : 'Could not load Git history.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [client, cwd, revision, pages])

  useEffect(() => {
    if (!selectedCommit) return
    let active = true
    setReview(null)
    setReviewError(null)
    const sha = selectedCommit.sha
    void (async () => {
      try {
        const data = await readCommitReview(client, cwd, sha)
        const files = await splitReviewPatch(data.patch, () => active)
        if (active && files)
          setReview({ client, cwd, sha, files, completeContext: data.completeContext })
      } catch (cause) {
        if (active)
          setReviewError(cause instanceof Error ? cause.message : 'Could not load commit diff.')
      }
    })()
    return () => {
      active = false
    }
  }, [client, cwd, selectedCommit?.sha])

  const currentReview =
    review?.client === client && review.cwd === cwd && review.sha === selectedCommit?.sha
      ? review
      : null

  return (
    <section>
      <h3>History</h3>
      {error && <p role="alert">{error}</p>}
      {commits.map((commit) => (
        <button
          className={styles.row}
          type="button"
          key={commit.sha}
          onClick={() => setSelectedCommit(commit)}
        >
          <span>{commit.short_sha}</span>
          <span>{commit.subject}</span>
        </button>
      ))}
      {loading && <p role="status">Loading history…</p>}
      {hasMore && !loading && (
        <button type="button" onClick={() => setPages((value) => value + 1)}>
          Show more
        </button>
      )}
      {selectedCommit && (
        <section>
          <h3>{selectedCommit.subject}</h3>
          {selectedCommit && (
            <div>
              <p>
                {selectedCommit.short_sha} · {selectedCommit.author} ·{' '}
                {new Date(selectedCommit.authored_at * 1000).toLocaleString()}
              </p>
              {selectedCommit.body && <pre className={styles.patch}>{selectedCommit.body}</pre>}
              <p>
                +{selectedCommit.additions} −{selectedCommit.deletions}
              </p>
            </div>
          )}
          {reviewError && <p role="alert">{reviewError}</p>}
          {!currentReview && !reviewError && <p role="status">Loading diff…</p>}
          {currentReview && !currentReview.completeContext && (
            <p>Some unchanged context is unavailable.</p>
          )}
          {currentReview && (
            <ReviewFiles
              key={selectedCommit.sha}
              files={currentReview.files}
              completeContext={currentReview.completeContext}
            />
          )}
        </section>
      )}
    </section>
  )
}
