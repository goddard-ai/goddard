import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import styles from './terminal-close-dialog.style'

const Action = createButton(styles.action)

export function TerminalCloseDialog({
  count,
  title,
  running,
  confirm,
  cancel,
}: {
  count: number
  title?: string
  running: boolean
  confirm: () => void
  cancel: () => void
}) {
  return (
    <AlertDialog.Root
      open={count > 0}
      onOpenChange={(open) => {
        if (!open) cancel()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup className={styles.card}>
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>
              {count > 1
                ? `Kill all ${count} terminal panes?`
                : `Kill ${title?.trim() || 'this terminal'}?`}
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {count > 1
                ? 'Closing this group will stop every shell and running command in it.'
                : running
                  ? 'A command is still running in this shell. Closing the terminal kills the process.'
                  : 'Closing the terminal will stop its shell and any running command.'}
            </AlertDialog.Description>
          </div>
          <div className={styles.actions}>
            <Action type="button" autoFocus onClick={confirm}>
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
                <path d="M3 6h18M8 6V4h8v2m3 0-1 14H6L5 6m4 4v6m6-6v6" />
              </svg>
              Kill Terminal
            </Action>
            <AlertDialog.Close className={styles.action()}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="M6 6l12 12M6 18 18 6" />
              </svg>
              Cancel
            </AlertDialog.Close>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
