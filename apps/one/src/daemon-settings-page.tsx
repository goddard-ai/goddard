import { subscribe } from 'onyxia/valtio'
import { ProcessInfo } from 'one/macos/Foundation'
import { BuildCard } from './build-card'
import { buildLabel, debugBuildRows } from './daemon-settings'
import { ListenerSettings } from './listener-settings'
import type { ManagedListener } from './managed-listener-core'
import type { WakuClient } from '@waku/client'
import { AlertDialog, Input } from 'one/ui'
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { RemoteHostSettings, type WorkspaceCatalogs } from './remote-host-settings'
import { daemonSections, keepAwake, listenerRows } from './daemon-settings'
import styles from './daemon-settings-page.style'

const appBuild = buildLabel(
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_VERSION ?? null,
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_COMMIT,
)

function KeepAwake({ client }: { client: WakuClient | null }) {
  const [enabled, setEnabled] = useState<boolean | null>(null)
  const [pending, setPending] = useState(false)
  const [failed, setFailed] = useState(false)
  const generation = useRef(0)
  async function update(value?: boolean) {
    if (!client) return
    const request = ++generation.current
    const current = () => generation.current === request
    setPending(true)
    setFailed(false)
    try {
      const next = await keepAwake(client, value, current)
      if (current()) setEnabled(next)
    } catch {
      if (current()) setFailed(true)
    } finally {
      if (current()) setPending(false)
    }
  }
  useEffect(() => {
    setEnabled(null)
    setPending(false)
    setFailed(false)
    void update()
    return () => {
      generation.current++
    }
  }, [client])
  return (
    <section className={styles.card}>
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4zM17 8h2a3 3 0 0 1 0 6h-2M6 2v3m4-3v3m4-3v3" />
      </svg>
      <div className={styles.info}>
        <h2 className={styles.label}>Keep awake</h2>
        <div className={styles.description}>
          Stop this machine from sleeping so the mobile and web apps can reach it. On AC power it
          stays awake even with the lid closed.
        </div>
        {failed && (
          <button type="button" className={styles.retry} onClick={() => void update()}>
            Could not load daemon settings. Retry
          </button>
        )}
      </div>
      <button
        type="button"
        role="switch"
        aria-label="Keep awake"
        aria-checked={!!enabled}
        disabled={!client || pending || enabled === null}
        className={enabled ? styles.on : styles.off}
        onClick={() => void update(!enabled)}
      >
        <span className={styles.thumb} />
      </button>
    </section>
  )
}

export function DaemonSettingsPage({
  catalogs,
  client,
  external,
  listener,
  add,
  onCustomCommands,
  close,
}: {
  catalogs: WorkspaceCatalogs
  client: WakuClient | null
  external: boolean
  listener: ManagedListener | null
  add: boolean
  onCustomCommands: () => void
  close(): void
}) {
  const [query, setQuery] = useState('')
  const sections = daemonSections(query, external)
  const builds = debugBuildRows(
    query,
    appBuild,
    buildLabel(client?.version ?? null, client?.commit),
  )
  const listenerMode = useSyncExternalStore(
    (notify) => (listener ? subscribe(listener.state, notify) : () => {}),
    () =>
      !listener?.state.settings?.enabled
        ? 'off'
        : !client || listener.state.pending || listener.state.uncertain
          ? 'unconfirmed'
          : 'active',
  )
  const rows = listenerRows(query, listenerMode !== 'off', listenerMode === 'active')
  const visible =
    builds.length > 0 ||
    Object.values(sections).some(Boolean) ||
    (!!listener && Object.values(rows).some(Boolean))
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Popup className={styles.page}>
          <aside className={styles.sidebar}>
            <AlertDialog.Close className={styles.back}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
                fill="none"
                aria-hidden="true"
              >
                <path d="M20 12H4m7-7-7 7 7 7" />
              </svg>
              Back
            </AlertDialog.Close>
            <Input
              aria-label="Search Settings"
              className={styles.search}
              placeholder="Search Settings"
              value={query}
              onValueChange={setQuery}
            />
            {visible && (
              <button
                type="button"
                aria-current="page"
                className={styles.nav}
                onClick={() => setQuery('')}
              >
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
                Daemon
              </button>
            )}
          </aside>
          <div className={styles.content}>
            <div className={styles.inner}>
              <AlertDialog.Title className={styles.title}>Daemon</AlertDialog.Title>
              {listener && (
                <ListenerSettings
                  rows={rows}
                  listener={listener}
                  client={client}
                  searching={!!query.trim()}
                />
              )}
              <div hidden={!sections.hosts}>
                <RemoteHostSettings catalogs={catalogs} add={add} />
              </div>
              {sections.external && (
                <section className={styles.card}>
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 24 24"
                    stroke="currentColor"
                    strokeWidth="2"
                    fill="none"
                    aria-hidden="true"
                  >
                    <path d="m2 22 4-4m12-12 4-4M8 12l4 4-2 2a3 3 0 0 1-4-4zM16 12l-4-4 2-2a3 3 0 0 1 4 4zM9 13l2-2m0 4 2-2" />
                  </svg>
                  <div className={styles.info}>
                    <h2 className={styles.label}>External daemon</h2>
                    <div className={styles.description}>
                      This desktop is connected to a daemon managed outside Goddard. Configure its
                      listener, browser origins, and token on that host.
                    </div>
                  </div>
                </section>
              )}
              {sections.awake && <KeepAwake client={client} />}
              {sections.commands && (
                <section className={styles.card}>
                  <div className={styles.info}>
                    <h2 className={styles.label}>Custom commands</h2>
                  </div>
                  <button type="button" disabled={!client?.connected} onClick={onCustomCommands}>
                    Manage commands
                  </button>
                </section>
              )}
              {builds.length > 0 && <BuildCard rows={builds} />}
              {!visible && <div>No settings match your search.</div>}
            </div>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
