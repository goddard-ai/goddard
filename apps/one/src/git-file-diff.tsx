import { VirtualList } from 'one/ui'
import { useEffect, useState } from 'react'
import type { DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'
import styles from './git-file-diff.style'

export function GitFileDiff({ path, patch }: { path: string; patch: string }) {
  const [showRaw, setShowRaw] = useState(false)
  const [result, setResult] = useState<{ patch: string; lines: DiffLine[] } | null>(null)
  useEffect(() => {
    let active = true
    void parseGitReviewDiff(patch, () => active).then((lines) => {
      if (active && lines) setResult({ patch, lines })
    })
    return () => {
      active = false
    }
  }, [patch])
  if (!patch) return <p>No text diff available.</p>
  const lines = result?.patch === patch ? result.lines : null
  return (
    <div className={styles.panel}>
      <button type="button" onClick={() => setShowRaw((value) => !value)}>
        {showRaw ? 'Show formatted diff' : 'Show full diff'}
      </button>
      {showRaw || (lines && !lines.length) ? (
        <pre className={styles.raw}>{patch}</pre>
      ) : !lines ? (
        <p role="status">Loading diff…</p>
      ) : (
        <div className={styles.list} aria-label={`Changes in ${path}`}>
          <VirtualList
            key={path}
            style={styles.virtualList}
            items={lines}
            itemKey={(_, index) => String(index)}
            estimatedRowHeight={18}
            renderItem={(line) => (
              <div
                className={`${styles.row} ${line.kind === 'add' ? styles.added : line.kind === 'remove' ? styles.removed : ''}`}
              >
                <span className={styles.gutter} aria-hidden="true">
                  {line.newLine ?? line.oldLine ?? ''}
                </span>
                <span
                  className={styles.text}
                  aria-label={
                    line.kind === 'add'
                      ? `Added: ${line.text}`
                      : line.kind === 'remove'
                        ? `Removed: ${line.text}`
                        : undefined
                  }
                >
                  {line.text}
                </span>
              </div>
            )}
          />
        </div>
      )}
    </div>
  )
}
