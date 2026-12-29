import { SettingTitle } from './setting-title'
import type { ComputerAppGrant, ComputerPermissions, WakuClient } from '@waku/client'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useRef, useState } from 'react'
import { bundleIcon } from './workspace-open-in.macos'
import {
  computerRows,
  probeComputerPermissions,
  type ComputerEdit,
  type computerValues,
  type matchingComputerRows,
} from './computer-settings'
import dialog from './archive-dialog.style'
import page from './daemon-settings-page.style'
import styles from './computer-settings-page.style'

const Action = createButton(() => styles.action)

function Label({ name }: { name: keyof typeof computerRows }) {
  const row = computerRows[name]
  return (
    <>
      <svg
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d={row.icon} />
      </svg>
      <div className={page.info}>
        <h2
          className={
            name === 'accessibility' || name === 'screenRecording' ? styles.name : page.label
          }
        >
          <SettingTitle>{row.title}</SettingTitle>
        </h2>
        <div className={page.description}>{row.description}</div>
      </div>
    </>
  )
}

function AppIcon({ bundleId }: { bundleId: string }) {
  const [icon, setIcon] = useState<string | null>(null)
  useEffect(() => {
    try {
      setIcon(bundleIcon(bundleId))
    } catch {
      setIcon(null)
    }
  }, [bundleId])
  return icon ? <img alt="" className={styles.icon} src={icon} /> : <div className={styles.icon} />
}

// A search can place the permission controls in two sections. They share
// one passive probe and one in-flight guard for explicit permission requests.
export function useComputerPermissions(client: WakuClient | null) {
  const [permissions, setPermissions] = useState<ComputerPermissions | null>(null)
  const [checking, setChecking] = useState(false)
  const [error, setError] = useState(false)
  const generation = useRef(0)
  const inFlight = useRef(false)

  async function check(prompt: boolean) {
    if (!client || inFlight.current) return
    const owner = generation.current
    inFlight.current = true
    setChecking(true)
    setError(false)
    try {
      const result = await probeComputerPermissions(client, prompt)
      if (generation.current === owner) setPermissions(result)
    } catch {
      if (generation.current === owner) {
        setPermissions(null)
        setError(true)
      }
    } finally {
      if (generation.current === owner) {
        inFlight.current = false
        setChecking(false)
      }
    }
  }
  useEffect(() => {
    setPermissions(null)
    setChecking(false)
    setError(false)
    if (client) void check(false)
    return () => {
      generation.current++
      inFlight.current = false
    }
  }, [client])

  return { permissions, checking, error, generation, check }
}

export function ComputerSettingsPage({
  probe,
  local,
  values,
  rows,
  searching,
  pending,
  failed,
  update,
}: {
  probe: ReturnType<typeof useComputerPermissions>
  local: boolean
  values: ReturnType<typeof computerValues>
  rows: ReturnType<typeof matchingComputerRows>
  searching: boolean
  pending: boolean
  failed: boolean
  update(edit?: ComputerEdit): Promise<boolean | undefined>
}) {
  const [confirm, setConfirm] = useState<ComputerAppGrant | null>(null)
  const { permissions, checking, error, generation, check } = probe

  async function toggle() {
    const owner = generation.current
    const enabled = !values.enabled
    const saved = await update({ enabled })
    if (saved && enabled && owner === generation.current) void check(true)
  }

  const selected =
    !searching &&
    rows.apps &&
    confirm &&
    values.apps.find((app) => app.bundleId === confirm.bundleId && app.appName === confirm.appName)
  useEffect(() => {
    if (confirm && !selected) setConfirm(null)
  }, [confirm, selected])
  return (
    <>
      {rows.enabled && (
        <section className={page.card}>
          <Label name="enabled" />
          <button
            type="button"
            role="switch"
            aria-label={computerRows.enabled.title}
            aria-checked={values.enabled}
            disabled={pending || (checking && !values.enabled)}
            className={values.enabled ? page.on : page.off}
            onClick={() => void toggle()}
          >
            <span className={page.thumb} />
          </button>
        </section>
      )}
      {local && (rows.access || rows.screenRecording || rows.accessibility) && (
        <section className={styles.card}>
          {rows.access && (
            <div className={styles.header}>
              <Label name="access" />
            </div>
          )}
          {(['screenRecording', 'accessibility'] as const).map(
            (name) =>
              rows[name] && (
                <div key={name} className={styles.permission}>
                  <Label name={name} />
                  {permissions?.[name] ? (
                    <div className={styles.granted}>
                      <svg
                        width="12"
                        height="12"
                        viewBox="0 0 24 24"
                        stroke="currentColor"
                        strokeWidth="2"
                        fill="none"
                        aria-hidden="true"
                      >
                        <path d="m4 12 5 5L20 6" />
                      </svg>
                      Access Granted
                    </div>
                  ) : (
                    <Action
                      type="button"
                      aria-label={'Grant Access for ' + computerRows[name].title}
                      disabled={checking || pending}
                      onClick={() => void check(true)}
                    >
                      Grant Access
                    </Action>
                  )}
                </div>
              ),
          )}
          {!searching && (
            <div className={styles.check}>
              <Action
                type="button"
                disabled={checking || pending}
                onClick={() => void check(false)}
              >
                {checking ? 'Checking…' : 'Recheck'}
              </Action>
            </div>
          )}
          {error && (
            <div role="alert" className={page.retry}>
              Could not check Computer Use permissions
            </div>
          )}
        </section>
      )}
      {rows.apps && (
        <section className={styles.card}>
          <div className={styles.header}>
            <Label name="apps" />
          </div>
          {!searching && values.apps.length === 0 && (
            <div className={styles.empty}>
              No apps are always allowed. Task-scoped grants stay in memory only
            </div>
          )}
          {!searching &&
            values.apps.map((app) => (
              <div key={app.bundleId} className={styles.app}>
                {local && <AppIcon bundleId={app.bundleId} />}
                <div className={page.info}>
                  <div className={styles.name}>{app.appName}</div>
                  <div className={styles.identifier}>{app.bundleId}</div>
                </div>
                <Action
                  type="button"
                  disabled={pending}
                  aria-label={'Revoke access for ' + app.appName}
                  onClick={() => setConfirm(app)}
                >
                  Revoke
                </Action>
              </div>
            ))}
        </section>
      )}
      {failed && (
        <button type="button" className={page.retry} onClick={() => void update()}>
          Could not update Computer Use settings. Reload
        </button>
      )}
      {selected && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) setConfirm(null)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Revoke {selected.appName}'s access?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  Sessions stop being able to drive this app until it's allowed again.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <AlertDialog.Close className={dialog.row}>Cancel</AlertDialog.Close>
                <button
                  type="button"
                  className={dialog.row}
                  disabled={pending}
                  onClick={() => {
                    setConfirm(null)
                    void update({ revoke: selected })
                  }}
                >
                  Revoke
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
