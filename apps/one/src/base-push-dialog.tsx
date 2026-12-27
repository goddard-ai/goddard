import { createContext, useEffect, useRef } from 'react'
import { AlertDialog } from 'one/ui'
import { One } from 'one'
import { createButton } from 'onyxia/pandacss'
import { GitActionIcon } from './git-action-icon'
import { useGitModalKeys } from './use-git-shortcuts'
import type { BasePushFailure } from './landed-push-action'
import type { SyncScope } from './palette-sync'
import commit from './git-commit-dialog.style'
import styles from './base-push-dialog.style'

export type PushRecovery = { failure: BasePushFailure; scope: SyncScope; refresh?: () => void }
export const ShowPushFailure = createContext<
  ((failure: BasePushFailure, refresh: () => void) => boolean) | null
>(null)
const Action = createButton(styles.action)

export function BasePushDialog({
  failure,
  dismiss,
  retry,
  notify,
}: {
  failure: BasePushFailure
  dismiss: () => void
  retry: () => void
  notify: (message: string) => void
}) {
  const card = useRef<HTMLDivElement>(null)
  useEffect(() => {
    card.current?.focus()
  }, [failure])
  const { base, upstream, kind, message } = failure
  const keys = useGitModalKeys(failure, dismiss, retry, 'PushBaseDialog')
  async function copy() {
    try {
      if (!(await One.Clipboard.setString(message))) throw new Error()
      notify('Copied')
    } catch {
      notify('Could not copy the error.')
    }
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={commit.scrim} onClick={dismiss} />
        <AlertDialog.Popup ref={card} tabIndex={0} className={styles.card} {...keys}>
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>Couldn't push {base}</AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {kind === 'rejected'
                ? upstream +
                  ' has commits ' +
                  base +
                  " doesn't — sync " +
                  base +
                  ', then push again.'
                : kind === 'sync'
                  ? 'Syncing ' + base + ' failed — the error from Git is below.'
                  : 'The push failed — the error from Git is below.'}
            </AlertDialog.Description>
            <div className={styles.detail}>{message}</div>
          </div>
          <div className={styles.actions}>
            <Action type="button" onClick={retry}>
              <GitActionIcon size={13} name={kind === 'push' ? 'push' : 'sync'} />
              {kind === 'push' ? 'Retry Push' : 'Sync & Retry Push'}
            </Action>
            <Action type="button" onClick={() => void copy()}>
              <GitActionIcon size={13} name="copy" />
              Copy Error
            </Action>
            <Action type="button" onClick={dismiss}>
              <GitActionIcon size={13} name="close" />
              Cancel
            </Action>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
