import { syncNotices } from './friend-sync-alerts'
import type { SyncAlertInfo, WakuClient } from '@waku/client'
import { transferProgress } from './friend-transfers'
import { AlertDialog } from 'one/ui'
import { createContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { watchFriendMessages, type FriendMenu, type FriendPrompt } from './friend-messages'
import styles from './archive-dialog.style'

export const SyncAlerts = createContext<SyncAlertInfo[]>([])
export const TransferProgress = createContext<ReturnType<typeof transferProgress>>(null)
export const FriendMessages = createContext<FriendMenu | null>(null)

export function FriendMessageProvider({
  client,
  report,
  children,
}: {
  client: WakuClient | null
  report(message: string): void
  children: ReactNode
}) {
  const [alerts, setAlerts] = useState<SyncAlertInfo[]>([])
  const [progress, setProgress] = useState<ReturnType<typeof transferProgress>>(null)
  const [menu, setMenu] = useState<FriendMenu | null>(null)
  const [prompt, setPrompt] = useState<FriendPrompt | null>(null)
  const notice = useRef(report)
  notice.current = report
  useLayoutEffect(() => {
    let previous = new Set<string>()
    if (!client) {
      setAlerts([])
      setProgress(null)
      setMenu(null)
      setPrompt(null)
      return
    }
    return watchFriendMessages(
      client,
      setMenu,
      setPrompt,
      (message) => notice.current(message),
      (state) => {
        setProgress(transferProgress(state?.transfers ?? []))
        const next = state?.syncAlerts ?? []
        if (state) {
          for (const message of syncNotices(previous, next)) notice.current(message)
          previous = new Set(next.map((alert) => alert.id))
        }
        setAlerts(next)
      },
    )
  }, [client])
  return (
    <FriendMessages.Provider value={menu}>
      <TransferProgress.Provider value={progress}>
        <SyncAlerts.Provider value={alerts}>{children}</SyncAlerts.Provider>
      </TransferProgress.Provider>
      {prompt && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) prompt.cancel()
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={styles.dialog}>
              <div className={styles.header}>
                <AlertDialog.Title className={styles.title}>
                  Send this message to {prompt.recipient.name}?
                </AlertDialog.Title>
              </div>
              <div className={styles.buttons}>
                <button autoFocus type="button" className={styles.row} onClick={prompt.cancel}>
                  Cancel
                </button>
                <button type="button" className={styles.row} onClick={prompt.confirm}>
                  Send
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </FriendMessages.Provider>
  )
}
