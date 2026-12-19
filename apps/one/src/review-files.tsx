import { useState } from 'react'
import { GitFileDiff } from './git-file-diff'
import type { ReviewFile } from './workspace-review-data'
import styles from './review-files.style'

export function ReviewFiles({ files }: { files: readonly ReviewFile[] }) {
  const [selected, setSelected] = useState(0)
  const file = files[selected]
  if (!files.length) return <p>No changes.</p>
  return (
    <>
      <div className={styles.files} aria-label="Changed files">
        {files.map((item, index) => (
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
      {file && <GitFileDiff key={selected} path={file.label} patch={file.patch} />}
    </>
  )
}
