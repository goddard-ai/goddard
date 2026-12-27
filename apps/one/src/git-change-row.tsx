import type { GitFileChange } from '@waku/client'
import { Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { FileTypeIcon } from './file-type-icon-view'
import { changeStatus } from './git-change-list'
import styles from './git-change-row.style'

const Review = createButton(() => styles.review)
const Stage = createButton(() => styles.stage)

export function GitChangeRow({
  file,
  staged,
  blocked,
  onReview,
  onStage,
}: {
  file: GitFileChange
  staged: boolean
  blocked: boolean
  onReview: () => void
  onStage: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const action = desktopText(locale, staged ? 'git_panel.unstage' : 'git_panel.stage')
  const section = desktopText(locale, staged ? 'git_panel.staged' : 'git_panel.changes')
  return (
    <div className={styles.row}>
      <Review
        type="button"
        onClick={onReview}
        aria-label={`${section}, ${file.status}, ${file.path}${file.untracked ? '' : `, +${file.additions} -${file.deletions}`}`}
      >
        <span className={styles.status} data-change={changeStatus(file.status)}>
          {file.status}
        </span>
        <FileTypeIcon name={file.path.slice(file.path.lastIndexOf('/') + 1)} size={13} />
        <Tooltip.Root>
          <Tooltip.Trigger render={<span />} className={styles.path}>
            {file.path}
          </Tooltip.Trigger>
          <Tooltip.Popup className={styles.tip} side="top">
            {file.path}
          </Tooltip.Popup>
        </Tooltip.Root>
        {!file.untracked && (
          <>
            <span className={styles.additions}>+{file.additions}</span>
            <span className={styles.deletions}>-{file.deletions}</span>
          </>
        )}
      </Review>
      <Tooltip.Root>
        <Tooltip.Trigger
          render={<Stage type="button" />}
          disabled={blocked}
          aria-label={action + ' ' + file.path}
          onClick={onStage}
        >
          <svg
            width="11"
            height="11"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="M5 12h14" />
            {!staged && <path d="M12 5v14" />}
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup className={styles.tip} side="top">
          {action}
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
  )
}
