import { useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { AlertDialog } from 'one/ui'
import type { SyncAlertInfo, Command } from '@waku/client'
import { alertKey, matchesSyncAlert, syncAlertText } from './friend-sync-alerts'
import styles from './friend-settings-page.style'
import dialog from './archive-dialog.style'

const Button = createButton(() => styles.button)

type Props = {
  alerts: SyncAlertInfo[]
  query: string
  busy: boolean
  run(command: Command): void
  resolve(alert: SyncAlertInfo): void
}
export function FriendSyncAlertCard({ alerts, query, busy, run, resolve }: Props) {
  const [abort, setAbort] = useState<string>()
  const visible = alerts.filter((alert) => matchesSyncAlert(alert, query))
  if (!visible.length && (!query.trim() || !'sync alerts'.includes(query.trim().toLowerCase())))
    return null
  return (
    <section className={styles.card}>
      <h2 className={styles.title}>Sync alerts</h2>
      {visible.map((alert) => {
        const key = alertKey(alert)
        const { title, hint } = syncAlertText(alert)
        const alertId = alert.id
        return (
          <div className={styles.row} key={key}>
            <div className={styles.name}>
              {title}
              <div className={styles.meta}>{hint}</div>
            </div>
            {alert.kind === 'conflict' ? (
              <>
                <Button type="button" disabled={busy} onClick={() => resolve(alert)}>
                  Resolve in chat
                </Button>
                <Button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    run({ type: 'friendSyncAlertAction', alertId, action: 'mergeInstead' })
                  }
                >
                  Merge instead
                </Button>
                <Button type="button" disabled={busy} onClick={() => setAbort(key)}>
                  Abort
                </Button>
                {abort === key && (
                  <AlertDialog.Root
                    open
                    onOpenChange={(open) => {
                      if (!open) setAbort(undefined)
                    }}
                  >
                    <AlertDialog.Viewport>
                      <AlertDialog.Backdrop />
                      <AlertDialog.Popup className={dialog.dialog}>
                        <div className={dialog.header}>
                          <AlertDialog.Title className={dialog.title}>
                            Abort the sync on {alert.branch}?
                          </AlertDialog.Title>
                          <AlertDialog.Description className={dialog.description}>
                            The stopped sync is thrown away and the branch pauses until you sync it
                            manually.
                          </AlertDialog.Description>
                        </div>
                        <div className={dialog.buttons}>
                          <button
                            type="button"
                            autoFocus
                            className={dialog.row}
                            onClick={() => setAbort(undefined)}
                          >
                            Cancel
                          </button>
                          <button
                            type="button"
                            disabled={busy}
                            className={dialog.row}
                            onClick={() => {
                              setAbort(undefined)
                              run({ type: 'friendSyncAlertAction', alertId, action: 'abort' })
                            }}
                          >
                            Abort
                          </button>
                        </div>
                      </AlertDialog.Popup>
                    </AlertDialog.Viewport>
                  </AlertDialog.Root>
                )}
              </>
            ) : (
              <Button
                type="button"
                disabled={busy}
                onClick={() =>
                  run({ type: 'friendSyncNow', linkId: alert.linkId, branch: alert.branch })
                }
              >
                Sync now
              </Button>
            )}
            <Button
              type="button"
              disabled={busy}
              onClick={() => run({ type: 'friendSyncAlertAction', alertId, action: 'dismiss' })}
            >
              Dismiss
            </Button>
          </div>
        )
      })}
    </section>
  )
}
