import type { PairedClientInfo, WakuClient } from '@waku/client'
import { useLayoutEffect, useState } from 'react'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { pairingRows, watchPairing, type PairingView } from './device-pairing'
import { sidebarAge } from './sidebar-age'
import styles from './friend-settings-page.style'
import dialog from './archive-dialog.style'

const Button = createButton(() => styles.button)

export function usePairingSettings(client: WakuClient | null, query: string) {
  const [view, setView] = useState<PairingView | null>(null)
  const [reload, setReload] = useState(0)
  useLayoutEffect(() => {
    setView(null)
    if (client) return watchPairing(client, setView)
  }, [client, reload])
  const rows = pairingRows(query, view?.state)
  return {
    visible: rows.requestsVisible || rows.devicesVisible,
    requests: (
      <>
        {view?.error && (
          <Button type="button" disabled={view.busy} onClick={() => setReload((n) => n + 1)}>
            Could not confirm pairing status. Refresh
          </Button>
        )}
        {view && rows.requestsVisible && (
          <section className={styles.card}>
            <h2 className={styles.title}>Pair requests</h2>
            {rows.pending.map((row) => (
              <div key={row.requestId} className={styles.row}>
                <div className={styles.name}>
                  {row.deviceName} · {row.transport}
                  <div className={styles.meta}>wants to connect to this daemon</div>
                </div>
                <Button
                  type="button"
                  disabled={view.busy || view.error}
                  onClick={() => view.respond(row, true)}
                >
                  Approve
                </Button>
                <Button
                  type="button"
                  disabled={view.busy || view.error}
                  onClick={() => view.respond(row, false)}
                >
                  Decline
                </Button>
              </div>
            ))}
          </section>
        )}
      </>
    ),
    devices: view && rows.devicesVisible && (
      <section className={styles.card}>
        <h2 className={styles.title}>Paired devices</h2>
        {rows.clients.map((device) => (
          <Device
            key={JSON.stringify([view.visit, device.clientId, device.name, device.addedAtMs])}
            device={device}
            view={view}
          />
        ))}
      </section>
    ),
  }
}

function Device({ device, view }: { device: PairedClientInfo; view: PairingView }) {
  const [confirm, setConfirm] = useState(false)
  return (
    <div className={styles.row}>
      <div className={styles.name}>
        {device.name}
        <div className={styles.meta}>paired {sidebarAge(device.addedAtMs, Date.now())} ago</div>
      </div>
      <Button type="button" disabled={view.busy || view.error} onClick={() => setConfirm(true)}>
        Revoke
      </Button>
      {confirm && (
        <AlertDialog.Root open onOpenChange={setConfirm}>
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Revoke {device.name}?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  The device loses access right away — it has to pair again to reconnect.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  onClick={() => setConfirm(false)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  disabled={view.busy || view.error}
                  onClick={() => {
                    setConfirm(false)
                    view.revoke(device)
                  }}
                >
                  Revoke
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </div>
  )
}
