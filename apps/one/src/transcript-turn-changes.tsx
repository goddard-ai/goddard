import type { WakuClient } from '@waku/client'
import type { CapturedTurnCheckpoint } from './checkpoint-coordinator'
import { createButton } from 'onyxia/pandacss'
import { useMemo, useState } from 'react'
import { GitFileHover } from './git-file-hover'
import { readWorkspaceReview, splitReviewPatch } from './workspace-review-data'
import styles from './transcript-turn-changes.style'

const Review = createButton(() => styles.review)
const Toggle = createButton(() => styles.toggle)
const Row = createButton(() => styles.row)

export function TranscriptTurnChangesPending() {
  return (
    <section className={styles.card} role="status">
      <div className={styles.header}>
        <div className={styles.icon}>
          <svg
            className={styles.spinner}
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="M21 12a9 9 0 1 1-9-9" />
          </svg>
        </div>
        <div className={styles.summary}>
          <strong>Checking for changes…</strong>
          <span className={styles.hint}>Queued messages send when this finishes</span>
        </div>
      </div>
    </section>
  )
}

export function TranscriptTurnChanges({
  checkpoint,
  client,
  cwd,
  taskId,
  turnId,
  turnCount,
  open,
  openFile,
  lastScroll,
}: {
  checkpoint: CapturedTurnCheckpoint['checkpoint']
  client: WakuClient
  cwd: string
  taskId: string
  turnId: string
  turnCount: number
  open: (path?: string) => void
  lastScroll: { current: number }
  openFile?: (target: string) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const { files, additions, deletions } = checkpoint
  const count = files.length
  const loadDiff = useMemo(() => {
    let pending:
      | Promise<{
          files: NonNullable<Awaited<ReturnType<typeof splitReviewPatch>>>
          completeContext: boolean
        }>
      | undefined
    return async (path: string) => {
      if (!pending) {
        pending = (async () => {
          const data = await readWorkspaceReview(client, cwd, {
            lastTurn: { session_id: taskId, turn_id: turnId, turn_count: turnCount },
          })
          const files = await splitReviewPatch(data.patch, () => true)
          return { files: files ?? [], completeContext: data.completeContext }
        })().catch((error) => {
          pending = undefined
          throw error
        })
      }
      const { files, completeContext } = await pending
      const file = files.find((item) => item.label === path)
      if (!file) throw new Error('This file is unavailable in the captured changes.')
      return { patch: file.patch, completeContext }
    }
  }, [client, cwd, taskId, turnId, turnCount, checkpoint.git_ref])
  return (
    <section className={styles.card} aria-label="Changed files">
      <header className={styles.header}>
        <div className={styles.icon}>
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Zm0 0v6h6M9 12h6m-3-3v6m-3 4h6" />
          </svg>
        </div>
        <div className={styles.summary}>
          <strong>
            {count} changed {count === 1 ? 'file' : 'files'}
          </strong>
          <div className={styles.counts}>
            <span className={styles.added} aria-label={`${additions} additions`}>
              +{additions}
            </span>
            <span className={styles.removed} aria-label={`${deletions} deletions`}>
              -{deletions}
            </span>
          </div>
        </div>
        <Review type="button" onClick={() => open()}>
          Review changes
        </Review>
      </header>
      <div className={styles.files}>
        {files.slice(0, expanded ? 12 : 3).map((file) => (
          <GitFileHover
            key={file.path}
            client={client}
            cwd={cwd}
            path={file.path}
            additions={file.additions}
            deletions={file.deletions}
            loadDiff={loadDiff}
            openFile={openFile}
            lastScroll={lastScroll}
          >
            <Row type="button" onClick={() => open(file.path)}>
              <span className={styles.path}>{file.path}</span>
              <span className={styles.added} aria-label={`${file.additions} additions`}>
                +{file.additions}
              </span>
              <span className={styles.removed} aria-label={`${file.deletions} deletions`}>
                -{file.deletions}
              </span>
            </Row>
          </GitFileHover>
        ))}
      </div>
      {count > 3 && (
        <Toggle type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          {expanded ? 'Show fewer files' : `Show ${count - 3} more files`}
          {expanded && count > 12 && (
            <span className={styles.hint}>Showing first 12 of {count}</span>
          )}
          <span className={styles.spacer} />
          <svg
            width="11"
            height="11"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d={expanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
          </svg>
        </Toggle>
      )}
    </section>
  )
}
