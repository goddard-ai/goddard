import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { GitFileDiff } from './git-file-diff'
import {
  readWorkspaceReview,
  splitReviewPatch,
  type ReviewFile,
  type WorkspaceReviewSource,
} from './workspace-review-data'
import styles from './workspace-review.style'

export function WorkspaceReview({
  client,
  cwd,
  revision,
  onClose,
}: {
  client: WakuClient
  cwd: string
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
  const current = data?.source === source ? data : null
  const file = current?.files[selected]
  return (
    <section className={styles.panel} aria-label="Review changes">
      <div className={styles.toolbar}>
        <label>
          Review{' '}
          <select
            aria-label="Review source"
            value={source}
            onChange={(event) => setSource(event.target.value as WorkspaceReviewSource)}
          >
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
      {file && <GitFileDiff key={`${source}:${selected}`} path={file.label} patch={file.patch} />}
    </section>
  )
}
