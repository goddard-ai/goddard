import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { readGitFile, type GitFileTarget } from './git-file-content'
import styles from './git-file-preview.style'

export function GitFilePreview({
  client,
  cwd,
  target,
  onClose,
}: {
  client: WakuClient
  cwd: string
  target: GitFileTarget
  onClose: () => void
}) {
  const [content, setContent] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let active = true
    setContent(null)
    setError(null)
    void readGitFile(client, cwd, target).then(
      (value) => {
        if (active) setContent(value)
      },
      (cause) => {
        if (active) setError(cause instanceof Error ? cause.message : 'Could not load the file.')
      },
    )
    return () => {
      active = false
    }
  }, [client, cwd, target.path, target.source])
  return (
    <section className={styles.panel} aria-label="File preview">
      <header className={styles.header}>
        <strong className={styles.title}>
          {target.path}
          {target.source === 'head' ? ' (HEAD)' : ''}
        </strong>
        <button type="button" onClick={onClose}>
          Close
        </button>
      </header>
      <span>Read-only</span>
      {error ? (
        <p role="alert">{error}</p>
      ) : content === null ? (
        <p role="status">Loading file…</p>
      ) : (
        <pre className={styles.content}>{content}</pre>
      )}
    </section>
  )
}
