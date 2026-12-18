import { useState } from 'react'
import { ActivityDiff } from './activity-diff'
import { parseUnifiedDiff } from './diff-presentation'
import styles from './git-panel.style'

export function GitFileDiff({ path, patch }: { path: string; patch: string }) {
  const [showRaw, setShowRaw] = useState(false)
  if (!patch) return <p>No text diff available.</p>
  const parsed = parseUnifiedDiff(patch)
  if (!parsed.lines.length) return <pre className={styles.patch}>{patch}</pre>
  return (
    <div>
      <button type="button" onClick={() => setShowRaw((value) => !value)}>
        {showRaw ? 'Show formatted diff' : 'Show full diff'}
      </button>
      {showRaw ? (
        <pre className={styles.patch}>{patch}</pre>
      ) : (
        <ActivityDiff changes={[{ path, diff: patch }]} />
      )}
    </div>
  )
}
