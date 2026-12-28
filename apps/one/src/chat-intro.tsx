import { useContext } from 'react'
import { createButton } from 'onyxia/pandacss'
import { AlertDialog } from 'one/ui'
import { DesktopLanguage, desktopText } from './desktop-language'
import { ManagedChatAvatar } from './managed-chat-rows'
import type { ChatRow } from './managed-chats'
import styles from './chat-intro.style'

const Start = createButton(() => styles.start)

export function ChatIntro({
  row,
  sidebar,
  panel,
  dismiss,
}: {
  row: ChatRow
  sidebar: number
  panel: number
  dismiss: () => void
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={styles.backdrop} />
        <AlertDialog.Popup
          className={styles.card}
          style={{ marginLeft: sidebar + 16, marginRight: panel + 16 }}
        >
          <div className={styles.body}>
            <div className={styles.heading}>
              <ManagedChatAvatar identity={row.identity} intro />
              <AlertDialog.Title className={styles.title}>
                {desktopText(locale, `${row.role}.intro_title`)}
              </AlertDialog.Title>
            </div>
            <AlertDialog.Description className={styles.description}>
              {desktopText(locale, `${row.role}.intro_description`)}
            </AlertDialog.Description>
          </div>
          <div className={styles.example}>
            <span className={styles.label}>{desktopText(locale, 'boss.intro_try')}</span>
            <span>{desktopText(locale, `${row.role}.intro_example`)}</span>
          </div>
          <div className={styles.actions}>
            <Start type="button" autoFocus onClick={dismiss}>
              {desktopText(locale, 'boss.intro_start')}
            </Start>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
