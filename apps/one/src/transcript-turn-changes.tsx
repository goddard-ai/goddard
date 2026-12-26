import type { Checkpoint } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { useState } from 'react'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './transcript-turn-changes.style'

const Review = createButton(() => styles.review)
const Row = createButton(() => styles.row)

export function TranscriptTurnChanges({ checkpoint, open }: {
  checkpoint: Checkpoint
  open: (path?: string) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const { files, additions, deletions } = checkpoint
  const count = files.length
  return (
    <section className={styles.card} aria-label="Changed files">
      <header className={styles.header}>
        <div className={styles.icon}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Zm0 0v6h6M9 12h6m-3-3v6m-3 4h6" />
          </svg>
        </div>
        <div className={styles.summary}>
          <strong>{count} changed {count === 1 ? 'file' : 'files'}</strong>
          <div className={styles.counts}>
            <span className={styles.added} aria-label={`${additions} additions`}>+{additions}</span>
            <span className={styles.removed} aria-label={`${deletions} deletions`}>−{deletions}</span>
          </div>
        </div>
        <Review type="button" onClick={() => open()}>Review changes</Review>
      </header>
      {files.slice(0, expanded ? 12 : 3).map((file) => (
        <Row key={file.path} type="button" onClick={() => open(file.path)}>
          <FileTypeIcon name={file.path.split('/').at(-1) ?? file.path} />
          <span className={styles.path}>{file.path}</span>
          <span className={styles.added} aria-label={`${file.additions} additions`}>+{file.additions}</span>
          <span className={styles.removed} aria-label={`${file.deletions} deletions`}>−{file.deletions}</span>
        </Row>
      ))}
      {count > 3 && (
        <Row type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          {expanded ? 'Show fewer files' : `Show ${count - 3} more files`}
          {expanded && count > 12 && <span className={styles.hint}>Showing first 12 of {count} files</span>}
        </Row>
      )}
    </section>
  )
}
