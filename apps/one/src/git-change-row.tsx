import type { GitFileChange } from '@waku/client'
import { Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { FileTypeIcon } from './file-type-icon-view'
import { changeStatus } from './git-change-list'
import { GitRowMenu, type GitRowAction } from './git-row-menu'
import styles from './git-change-row.style'

const Review = createButton(() => styles.review)
const Stage = createButton(() => styles.stage)

function FileManagerIcon() {
  return (
    <svg className={styles.fileMenuIcon} viewBox="0 0 16 16" aria-hidden="true">
      <path
        fill="currentColor"
        fillRule="evenodd"
        clipRule="evenodd"
        d="M4.75488 2.1416C5.30942 2.14164 5.74594 2.23705 6.11816 2.38965C6.48323 2.53934 6.76728 2.73817 7.00391 2.9043L7.02148 2.91699C7.47057 3.23238 7.8162 3.47463 8.55176 3.47461H11.333C12.7194 3.47484 13.8311 4.61217 13.8311 6L13.875 6.38281H13.8594C14.8729 6.38292 15.5982 7.3629 15.3018 8.33203L14.0068 12.5586C13.7703 13.3297 13.0576 13.8563 12.251 13.8564H3.83984C3.4199 13.8564 3.04144 13.7174 2.73828 13.4883L2.67383 13.4346C1.99907 12.9811 1.55577 12.2065 1.55566 11.3311L0.941406 4.66699C0.941406 3.2792 2.05315 2.1419 3.43945 2.1416H4.75488ZM4.7627 7.42969C4.56039 7.42972 4.3807 7.5625 4.32129 7.75586L3.08594 11.7891C2.96123 12.1965 3.18214 12.6072 3.54883 12.7529C3.63476 12.7768 3.74102 12.7958 3.88184 12.8086H12.251C12.5974 12.8085 12.9033 12.5821 13.0049 12.251L14.2998 8.02539C14.3901 7.72947 14.1688 7.42979 13.8594 7.42969H4.7627ZM3.43945 3.19141C2.64724 3.1917 1.99121 3.84481 1.99121 4.66699L2.49316 10.1201L3.32031 7.44922C3.51452 6.81571 4.10008 6.38284 4.7627 6.38281H12.8252L12.7812 6C12.7812 5.22902 12.2045 4.607 11.4795 4.53223L11.333 4.52441H8.55176C8.05756 4.52442 7.64464 4.44062 7.2666 4.2793C6.91453 4.12896 6.6274 3.92345 6.41797 3.77637L6.40039 3.76367C6.16212 3.59639 5.96404 3.46151 5.71973 3.36133C5.54113 3.28812 5.32754 3.2289 5.05176 3.2041L4.75488 3.19141H3.43945Z"
      />
    </svg>
  )
}

export function GitChangeRow({
  file,
  staged,
  blocked,
  busy,
  dismissPreview,
  onOpen,
  onDiscard,
  onIgnore,
  onReveal,
  onShowFiles,
  onReview,
  onStage,
}: {
  file: GitFileChange
  staged: boolean
  blocked: boolean
  busy: boolean
  dismissPreview: () => void
  onOpen: (source: 'worktree' | 'head') => void
  onDiscard: () => void
  onIgnore: () => void
  onReveal?: () => void
  onShowFiles: () => void
  onReview: () => void
  onStage: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const action = desktopText(locale, staged ? 'git_panel.unstage' : 'git_panel.stage')
  const section = desktopText(locale, staged ? 'git_panel.staged' : 'git_panel.changes')
  const deleted = file.status.startsWith('D')
  const actions: GitRowAction[] = [
    { label: desktopText(locale, 'git_panel.open_changes'), run: onReview },
    {
      label: desktopText(locale, 'git_panel.open_file'),
      disabled: busy || deleted,
      run: () => onOpen('worktree'),
    },
    {
      label: desktopText(locale, 'git_panel.open_file_head'),
      disabled: busy || file.untracked || /^[ACR]/.test(file.status),
      run: () => onOpen('head'),
    },
    {
      label: desktopText(locale, 'git_panel.discard_changes'),
      separatorBefore: true,
      disabled: blocked,
      run: onDiscard,
    },
    {
      label: desktopText(locale, staged ? 'git_panel.unstage_changes' : 'git_panel.stage_changes'),
      disabled: blocked,
      run: onStage,
    },
    { label: desktopText(locale, 'git_panel.add_to_gitignore'), disabled: blocked, run: onIgnore },
  ]
  const reveal = onReveal && !deleted
  if (reveal)
    actions.push({
      label: desktopText(locale, 'common.reveal_in_finder'),
      separatorBefore: true,
      icon: <FileManagerIcon />,
      run: onReveal,
    })
  actions.push({
    label: desktopText(locale, 'git_panel.reveal_in_files'),
    separatorBefore: !reveal,
    disabled: busy || deleted,
    run: onShowFiles,
  })
  return (
    <GitRowMenu
      label={file.path}
      actions={actions}
      onOpenChange={(open) => {
        if (open) dismissPreview()
      }}
    >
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
    </GitRowMenu>
  )
}
