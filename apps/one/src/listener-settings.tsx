import { SettingTitle } from './setting-title'
import type { ListenerRows } from './daemon-settings'
import { ListenerDetails } from './listener-details'
import type { WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { useEffect, useState } from 'react'
import type { ManagedListener, ListenerSettings as SavedListener } from './managed-listener-core'
import shared from './daemon-settings-page.style'
import styles from './listener-settings.style'

const noListener = proxy<{ settings: SavedListener | null }>({ settings: null })

// Search may split the two fields across headings. Apply and regenerate must
// always see the same pair of edits, even when one field is filtered out.
export function useListenerDraft(listener: ManagedListener | null) {
  const { settings } = useSnapshot(listener?.state ?? noListener)
  const enabled = !!settings?.enabled
  const savedPort = String(settings?.port ?? 34123)
  const savedOrigins = settings?.allowedOrigins.join(', ') ?? ''
  const [port, setPort] = useState(savedPort)
  const [origins, setOrigins] = useState(savedOrigins)
  useEffect(() => {
    setPort(savedPort)
    setOrigins(savedOrigins)
  }, [savedPort, savedOrigins, enabled])
  return { port, setPort, origins, setOrigins, savedPort, savedOrigins, enabled }
}

export function ListenerSettings({
  listener,
  draft,
  client,
  rows,
  searching,
}: {
  draft: ReturnType<typeof useListenerDraft>
  listener: ManagedListener
  client: WakuClient | null
  rows: ListenerRows
  searching: boolean
}) {
  const { settings, pending, error, uncertain } = useSnapshot(listener.state)
  const { port, setPort, origins, setOrigins, savedPort, savedOrigins, enabled } = draft
  const disabled = !client || !settings || pending
  function apply(value: boolean) {
    if (client && !disabled) void listener.apply(client, value, port, origins)
  }
  return (
    <>
      {rows.expose && (
        <section className={shared.card}>
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            fill="none"
            aria-hidden="true"
          >
            <path d="M2 8a16 16 0 0 1 20 0M5 12a11 11 0 0 1 14 0M8.5 16a6 6 0 0 1 7 0M12 20h.01" />
          </svg>
          <div className={shared.info}>
            <h2 className={shared.label}>
              <SettingTitle>Expose managed daemon</SettingTitle>{' '}
              <span className={styles.status}>
                {pending
                  ? 'Applying'
                  : !client || !settings
                    ? 'Disconnected'
                    : enabled
                      ? uncertain
                        ? 'Unknown'
                        : 'Exposed'
                      : 'Local only'}
              </span>
            </h2>
            <div className={shared.description}>
              Listen beyond this machine so another Goddard client can connect. Applies without
              restarting the daemon.
            </div>
            {error && (
              <div className={styles.error} role="alert">
                {error}
              </div>
            )}
          </div>
          <button
            type="button"
            role="switch"
            aria-label="Expose managed daemon"
            aria-checked={enabled}
            disabled={disabled}
            className={enabled ? shared.on : shared.off}
            onClick={() => apply(!enabled)}
          >
            <span className={shared.thumb} />
          </button>
        </section>
      )}
      {enabled && (rows.access || rows.port || rows.origins) && (
        <section className={styles.access}>
          {rows.access && (
            <>
              <h2 className={shared.label}>
                <SettingTitle>Listener access</SettingTitle>
              </h2>
              <div className={shared.description}>
                Browser origins must match exactly. Separate multiple origins with commas.
              </div>
            </>
          )}
          {rows.port && (
            <div className={styles.row}>
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
                fill="none"
                aria-hidden="true"
              >
                <rect x="2" y="2" width="20" height="8" rx="2" />
                <rect x="2" y="14" width="20" height="8" rx="2" />
                <path d="M6 6h1M6 18h1" />
              </svg>
              <div className={shared.info}>
                <div className={styles.label}>
                  <SettingTitle>Port</SettingTitle>
                </div>
                <div className={styles.hint}>
                  Goddard listens on all network interfaces at this port while exposure is enabled.
                </div>
              </div>
              <div className={styles.field}>
                <Input
                  aria-label="Port"
                  className={styles.port}
                  value={port}
                  disabled={disabled}
                  onValueChange={setPort}
                  placeholder="34123"
                />
              </div>
            </div>
          )}
          {rows.origins && (
            <div className={styles.row}>
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
                fill="none"
                aria-hidden="true"
              >
                <circle cx="12" cy="12" r="10" />
                <ellipse cx="12" cy="12" rx="4" ry="10" />
                <path d="M2 12h20" />
              </svg>
              <div className={shared.info}>
                <div className={styles.label}>
                  <SettingTitle>Allowed browser origins</SettingTitle>
                </div>
                <div className={styles.hint}>
                  Exact http:// or https:// origins allowed to open the WebSocket.
                </div>
              </div>
              <div className={styles.field}>
                <Input
                  aria-label="Allowed browser origins"
                  className={styles.origins}
                  value={origins}
                  disabled={disabled}
                  onValueChange={setOrigins}
                  placeholder="https://goddard.example.com, http://localhost:3001"
                />
              </div>
            </div>
          )}
          {!searching && (
            <div className={styles.actions}>
              <button
                type="button"
                className={styles.apply}
                disabled={disabled || (!error && port === savedPort && origins === savedOrigins)}
                onClick={() => apply(true)}
              >
                {pending ? 'Applying' : 'Apply'}
              </button>
            </div>
          )}
        </section>
      )}
      {enabled &&
        client &&
        !pending &&
        !uncertain &&
        (rows.details || rows.url || rows.token || rows.qr) && (
          <ListenerDetails
            key={String(rows.token) + String(rows.qr)}
            rows={rows}
            listener={listener}
            client={client}
            port={savedPort}
            searching={searching}
            regenerate={() => void listener.regenerate(client, port, origins)}
          />
        )}
    </>
  )
}
