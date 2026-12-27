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
import { daemonSections, daemonSwitch, experimentsAcknowledged, listenerRows, showExperiments, type DaemonSwitch } from './daemon-settings'
import { readMacDesktopState } from './legacy-terminal-state.macos'
import styles from './daemon-settings-page.style'

const appBuild = buildLabel(
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_VERSION ?? null,
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_COMMIT,
)

const warningKey = 'goddard.one.experiments-warning.v1'

function SettingsSwitch({ client, field }: { client: WakuClient | null; field: DaemonSwitch }) {
  const drafts = field === 'composer_drafts_experiment_enabled'
  const label = drafts ? 'Composer drafts' : 'Keep awake'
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
      const next = await daemonSwitch(field, client, value, current)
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
    const unsubscribe = client?.subscribeSettings((settings) => {
      generation.current++
      setEnabled(settings[field])
      setFailed(false)
      setPending(false)
    })
    void update()
    return () => {
      unsubscribe?.()
      generation.current++
    }
  }, [client, field])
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
        {drafts ? (
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8ZM14 2v6h6M8 13h8M8 17h8M8 9h2" />
        ) : <path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4zM17 8h2a3 3 0 0 1 0 6h-2M6 2v3m4-3v3m4-3v3" />}
      </svg>
      <div className={styles.info}>
        <h2 className={styles.label}>{label}</h2>
        <div className={styles.description}>
          {drafts
            ? 'Save and restore unfinished composer text and attachments across sessions and devices.'
            : 'Stop this machine from sleeping so the mobile and web apps can reach it. On AC power it stays awake even with the lid closed.'}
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
        aria-label={label}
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
  initialExperiments,
  catalogs,
  client,
  external,
  listener,
  add,
  onCustomCommands,
  close,
}: {
  initialExperiments: boolean
  catalogs: WorkspaceCatalogs
  client: WakuClient | null
  external: boolean
  listener: ManagedListener | null
  add: boolean
  onCustomCommands: () => void
  close(): void
}) {
  const [query, setQuery] = useState('')
  const [experiments, setExperiments] = useState(initialExperiments)
  const [acknowledged, setAcknowledged] = useState(false)
  useEffect(() => {
    try {
      const saved = localStorage.getItem(warningKey)
      setAcknowledged(experimentsAcknowledged(saved, saved === '1' ? null : readMacDesktopState()))
    } catch {
      // Unreadable preferences must leave the warning in place.
    }
  }, [])
  function acceptWarning() {
    setAcknowledged(true)
    try {
      localStorage.setItem(warningKey, '1')
    } catch {
      // Show the warning again on the next visit.
    }
  }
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
  const experimentsVisible = showExperiments(query, acknowledged)
  const showDraftsPage = experimentsVisible && (experiments || !visible)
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
                aria-current={!showDraftsPage ? 'page' : undefined}
                className={styles.nav}
                onClick={() => { setExperiments(false); setQuery('') }}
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
            {experimentsVisible && (
              <button
                type="button"
                aria-current={showDraftsPage ? 'page' : undefined}
                className={styles.nav}
                onClick={() => { setExperiments(true); setQuery('') }}
              >
                <svg width="16" height="16" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2" fill="none" aria-hidden="true">
                  <path d="M4 3h16M6 3v16a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V3M6 14h12" />
                </svg>
                Experiments
              </button>
            )}
          </aside>
          <div className={styles.content}>
            <div className={styles.inner}>
              <AlertDialog.Title className={styles.title}>
                {showDraftsPage ? 'Experiments' : 'Daemon'}
              </AlertDialog.Title>
              {showDraftsPage && !acknowledged && (
                <section className={styles.warning}>
                  <h2 className={styles.warningTitle}>
                    <svg width="16" height="16" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2" fill="none" aria-hidden="true">
                      <path d="M10.3 3.9 2 18.2A2 2 0 0 0 3.7 21h16.6a2 2 0 0 0 1.7-2.8L13.7 3.9a2 2 0 0 0-3.4 0ZM12 9v4m0 3v1" />
                    </svg>
                    Experiments can break things
                  </h2>
                  These are unfinished features. They may be buggy, change or disappear without notice,
                  and in the worst case corrupt your data. Unless you know what you're doing, it's best to leave them off.
                  <button type="button" className={styles.confirm} onClick={acceptWarning}>
                    I understand the risks — show experiments
                  </button>
                </section>
              )}
              {showDraftsPage && acknowledged && (
                <>
                  {!query.trim() && (
                    <div className={styles.intro}>
                      Unfinished features you can try early. Each is off by default, may change or disappear,
                      and can be turned off at any time.
                    </div>
                  )}
                  <section className={styles.group}>
                    <h2 className={styles.groupTitle}>Sessions &amp; agents</h2>
                    <SettingsSwitch client={client} field="composer_drafts_experiment_enabled" />
                  </section>
                </>
              )}
              <div hidden={showDraftsPage || !visible} className={styles.daemonCards}>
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
                {sections.awake && <SettingsSwitch client={client} field="keep_awake" />}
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
              </div>
              {!visible && !experimentsVisible && <div>No settings match your search.</div>}
            </div>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
