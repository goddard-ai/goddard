import type { WakuClient } from '@waku/client'
import { CheckoutLinks, ReviewFileLink } from './git-review-links'
import { AlertDialog } from 'one/ui'
import { useEffect, useRef } from 'react'
import { useGitModalKeys } from './use-git-shortcuts'
import { GitActionIcon } from './git-action-icon'
import type { ArchiveChoice, ArchiveWarning } from './task-archive'
import styles from './archive-dialog.style'

export function ArchiveDialog({
  warning,
  localClient,
  respond,
}: {
  warning: ArchiveWarning & { checkout: string | null }
  localClient: WakuClient | null
  respond: (accepted: ArchiveChoice) => void
}) {
  const { task, busy, preview, sweep, canClean, canAskAgent } = warning
  const card = useRef<HTMLDivElement>(null)
  useEffect(() => {
    card.current?.focus()
  }, [warning])
  const keys = useGitModalKeys(
    warning,
    () => respond(false),
    () => respond(true),
    'ArchiveDialog',
  )
  const title = task.title.trim() || task.auto_title?.trim()
  const { files, unpushed_commits: commits } = preview
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) respond(false)
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup ref={card} tabIndex={0} className={styles.dialog} {...keys}>
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>
              {sweep
                ? `Move ${title || 'this task'} to Dormant?`
                : `Archive ${title || 'this task'}?`}
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {sweep
                ? busy && (files.length || commits.length)
                  ? 'A turn is still in progress and its checkout has work in progress. Moving to Dormant stops the turn, snapshots the checkout, and removes the worktree; restoring brings it back.'
                  : busy
                    ? 'A turn is still in progress. Moving to Dormant stops it; restoring brings the task back.'
                    : 'Its checkout still has work in progress. Moving to Dormant snapshots it and removes the worktree; restoring brings it back.'
                : busy && (files.length || commits.length)
                  ? 'A turn is still in progress and its checkout has work in progress. Archiving stops the turn, snapshots the checkout, and removes the worktree; unarchiving restores it.'
                  : busy
                    ? 'A turn is still in progress. Archiving stops it; unarchiving restores the task.'
                    : 'Its checkout still has work in progress. Archiving snapshots it and removes the worktree; unarchiving restores it.'}
            </AlertDialog.Description>
            {canClean && (
              <div className={styles.description}>
                Clean worktree &amp; archive discards uncommitted changes. Unarchiving restores only
                committed work.
              </div>
            )}
          </div>
          {(files.length > 0 || commits.length > 0) && (
            <div className={styles.summary}>
              {files.length > 0 && (
                <div>
                  <div className={styles.heading}>{files.length} uncommitted files</div>
                  {warning.checkout && localClient ? (
                    <CheckoutLinks client={localClient} root={warning.checkout} local>
                      <ArchiveFiles files={files} linked />
                    </CheckoutLinks>
                  ) : (
                    <ArchiveFiles files={files} />
                  )}
                </div>
              )}
              {commits.length > 0 && (
                <div>
                  <div className={styles.heading}>{commits.length} unpushed commits</div>
                  {commits.map((commit, index) => (
                    <div key={index} className={styles.item}>
                      <GitActionIcon name="commit" size={12} />
                      <span className={styles.label}>{commit}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
          <div className={styles.buttons}>
            <button type="button" className={styles.row} onClick={() => respond(true)}>
              <ArchiveIcon name={sweep ? 'broom' : 'archive'} />
              {sweep ? 'Sweep' : 'Archive'}
            </button>
            {canClean && (
              <button type="button" className={styles.row} onClick={() => respond('clean')}>
                <ArchiveIcon name="broom" />
                Clean worktree &amp; archive
              </button>
            )}
            {canAskAgent && (
              <button type="button" className={styles.row} onClick={() => respond('agent')}>
                <ArchiveIcon name="bot" />
                Ask agent to clean up &amp; archive
              </button>
            )}
            <AlertDialog.Close className={styles.row}>
              <GitActionIcon name="close" />
              Cancel
            </AlertDialog.Close>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

function ArchiveFiles({
  files,
  linked,
}: {
  files: ArchiveWarning['preview']['files']
  linked?: boolean
}) {
  return files.map((file) => (
    <div key={file.path} className={styles.item}>
      <span className={styles.status}>{file.status}</span>
      <div className={styles.file}>
        {linked ? (
          <ReviewFileLink file={{ path: file.path, label: file.path }} status={file.status} />
        ) : (
          file.path
        )}
      </div>
    </div>
  ))
}

function ArchiveIcon({ name }: { name: 'archive' | 'broom' | 'bot' }) {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'bot' ? (
        <>
          <path d="M12 8V4H8M2 14h2m16 0h2M9 13v2m6-2v2" />
          <rect x="4" y="8" width="16" height="12" rx="2" />
        </>
      ) : name === 'broom' ? (
        <>
          <path d="m13 11 8.5-8.5" />
          <path d="M14.734 13.841a2 2 0 0 0-.314-2.42L12.58 9.58a2 2 0 0 0-2.421-.314l-7.657 4.461A1 1 0 0 0 2.3 15.3l6.403 6.403a1 1 0 0 0 1.571-.204z" />
          <path d="m5 18 2-2m.699-5.3 5.602 5.601" />
        </>
      ) : (
        <>
          <rect width="20" height="5" x="2" y="3" rx="1" />
          <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4" />
        </>
      )}
    </svg>
  )
}
