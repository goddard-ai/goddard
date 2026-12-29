import { useContext } from 'react'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage } from './desktop-language'
import { cleanupPrompt, type GitCleanup } from './git-settings-cleanup'
import panel from './git-panel.style'
import styles from './git-cleanup-dialog.style'

const Confirm = createButton(() => styles.confirm)

export function GitCleanupDialog({
  plan,
  cancel,
  confirm,
}: {
  plan: GitCleanup
  cancel(): void
  confirm(): void
}) {
  const prompt = cleanupPrompt(useContext(DesktopLanguage), plan)
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) cancel()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup
          className={panel.confirmCard}
          onKeyDown={(event) => {
            event.stopPropagation()
            if (event.key === 'Escape' && !event.nativeEvent.isComposing) {
              event.preventDefault()
              cancel()
            }
          }}
        >
          <AlertDialog.Title className={panel.confirmTitle}>{prompt.title}</AlertDialog.Title>
          <AlertDialog.Description className={panel.confirmText}>
            {prompt.detail}
          </AlertDialog.Description>
          <div className={panel.confirmActions}>
            <AlertDialog.Close autoFocus className={panel.cancel}>
              {prompt.cancel}
            </AlertDialog.Close>
            <Confirm onClick={confirm}>{prompt.confirm}</Confirm>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
