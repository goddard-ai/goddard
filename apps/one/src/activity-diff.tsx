import { DiffCodeRow } from './diff-code-row'
import type { ActivityFileChange } from '@waku/client'
import { useMemo } from 'react'
import { parseUnifiedDiff } from './diff-presentation'
import styles from './activity-diff.style'

export function ActivityDiff({ changes }: { changes: ActivityFileChange[] }) {
  const files = useMemo(() => {
    let remaining = 400
    return changes.flatMap((change) => {
      if (!change.diff) return []
      if (remaining === 0) return [{ change, lines: [], truncated: true }]
      const parsed = parseUnifiedDiff(change.diff, {
        syntaxPath: change.path,
        contextLines: 3,
        hidePositionedHunks: true,
      })
      const lines = parsed.lines.slice(0, remaining)
      remaining -= lines.length
      return [{ change, lines, truncated: parsed.truncated || lines.length < parsed.lines.length }]
    })
  }, [changes])
  if (!files.length) return null
  return (
    <div className={styles.body} tabIndex={0} aria-label="File changes">
      {files.map(({ change, lines, truncated }, fileIndex) => (
        <div key={`${change.path}-${fileIndex}`}>
          {files.length > 1 && (
            <div className={styles.file}>
              <span className={styles.filePath}>{change.path}</span>
              <span className={styles.additions}>+{change.additions ?? 0}</span>
              <span className={styles.deletions}>-{change.deletions ?? 0}</span>
            </div>
          )}
          {lines.map((line, index) => (
            <DiffCodeRow key={index} line={line} markerFallback />
          ))}
          {truncated && <div className={styles.note}>Additional diff lines omitted.</div>}
        </div>
      ))}
    </div>
  )
}
