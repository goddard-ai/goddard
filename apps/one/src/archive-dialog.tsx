import { AlertDialog } from 'one/ui'
import type { ArchiveWarning } from './task-archive'
import styles from './archive-dialog.style'

export function ArchiveDialog({
  warning,
  respond,
}: {
  warning: ArchiveWarning
  respond: (accepted: boolean) => void
}) {
  const { task, busy, preview, sweep } = warning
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
        <AlertDialog.Popup className={styles.dialog}>
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>
              {sweep
                ? `Move ${title || 'this task'} to Dormant?`
                : `Archive ${title || 'this task'}?`}
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {sweep ? (
                busy && (files.length || commits.length) ? (
                  'A turn is still in progress and its checkout has work in progress. Moving to Dormant stops the turn, snapshots the checkout, and removes the worktree; restoring brings it back.'
                ) : busy ? (
                  'A turn is still in progress. Moving to Dormant stops it; restoring brings the task back.'
                ) : (
                  'Its checkout still has work in progress. Moving to Dormant snapshots it and removes the worktree; restoring brings it back.'
                )
              ) : (
                <>
                  {busy && 'A turn is still in progress. Archiving stops it. '}
                  {files.length || commits.length
                    ? 'This checkout still has work in progress. Archiving snapshots it before removing the worktree. Unarchiving restores it.'
                    : 'Unarchiving restores the task.'}
                </>
              )}
            </AlertDialog.Description>
          </div>
          {(files.length > 0 || commits.length > 0) && (
            <div className={styles.summary}>
              {files.length > 0 && (
                <div>
                  <strong>{files.length} uncommitted files</strong>
                  {files.map((file) => (
                    <div key={file.path}>
                      {file.status} {file.path}
                    </div>
                  ))}
                </div>
              )}
              {commits.length > 0 && (
                <div>
                  <strong>{commits.length} unpushed commits</strong>
                  {commits.map((commit, index) => (
                    <div key={index}>{commit}</div>
                  ))}
                </div>
              )}
            </div>
          )}
          <div className={styles.buttons}>
            <button type="button" className={styles.row} onClick={() => respond(true)}>
              {sweep ? 'Sweep' : 'Archive'}
            </button>
            <AlertDialog.Close className={styles.row}>Cancel</AlertDialog.Close>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
