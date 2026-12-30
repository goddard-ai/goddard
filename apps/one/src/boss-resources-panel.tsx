import type { BossPanels } from './boss-panel-state'
import type { Reservation, WakuClient } from '@waku/client'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { useContext, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { DesktopSidePanel } from './desktop-side-panel'
import { SurfaceStrip } from './surface-chooser'
import { MarkerIcon } from './status-markers'
import {
  clearable,
  matchesReservation,
  resourceDuration,
  resourceGroups,
  resourceMonitor,
  resourceNames,
} from './boss-resources'
import panel from './pasted-text-attachment.style'
import dialog from './git-panel.style'
import styles from './boss-resources-panel.style'

const Toggle = createButton(() => styles.toggle)
const Clear = createButton(() => styles.clear)
const Stop = createButton(() => styles.stop)

function Capacity({ used, total }: { used: number; total: number }) {
  return (
    <span className={styles.capacity}>
      {used >= total && <MarkerIcon icon="x-bold" size={12} />}
      {used} / {total}
    </span>
  )
}

export function BossResourcesPanel({
  controls,
  visible,
  client,
  current,
}: {
  controls: BossPanels['resources']
  visible: boolean
  client: WakuClient
  current: () => boolean
}) {
  const locale = useContext(DesktopLanguage)
  const context = useRef({ locale, current })
  useLayoutEffect(() => {
    context.current = { locale, current }
  })
  const monitor = useMemo(
    () =>
      resourceMonitor(
        client,
        () => context.current.current(),
        () => context.current.locale,
      ),
    [client],
  )
  const { status, error, notice, busy, fresh } = useSnapshot(monitor.state)
  const expanded = useSnapshot(controls)
  const [target, confirm] = useState<Reservation | null>(null)
  useLayoutEffect(() => {
    confirm(null)
    if (visible) return monitor.watch()
  }, [monitor, visible])
  const canClear = fresh && error === null && !busy
  const valid = !!target && canClear && matchesReservation(status, target)
  useLayoutEffect(() => {
    if (target && !valid) confirm(null)
  }, [valid, target])
  const data = useMemo(() => (visible && status ? resourceGroups(status) : null), [visible, status])
  if (!visible) return null
  function holder(row: Reservation) {
    return (
      <div key={row.id} className={styles.holder}>
        <span>{row.purpose}</span>
        {!!row.resources.exclusive.length && (
          <span className={styles.details}>{row.resources.exclusive.join(', ')}</span>
        )}
        <span className={styles.details}>
          {desktopText(locale, 'resources.held_for', {
            duration: resourceDuration(row.duration_seconds),
          })}
        </span>
        {canClear && clearable(row) && (
          <Clear type="button" aria-description={row.purpose} onClick={() => confirm(row)}>
            {desktopText(locale, 'resources.clear')}
          </Clear>
        )}
      </div>
    )
  }
  return (
    <DesktopSidePanel
      data-boss-resources=""
      surface="resources"
      aria-label={desktopText(locale, 'right_panel.resources')}
      className={panel.panel}
    >
      <SurfaceStrip focusActive />
      <div className={styles.content}>
        {error !== null ? (
          <span role="alert" className={styles.message}>
            {error}
          </span>
        ) : (
          !status && <span role="status">{desktopText(locale, 'resources.loading')}</span>
        )}
        {notice && (
          <span role="status" className={styles.message}>
            {notice.type === 'failed'
              ? notice.message
              : notice.type === 'handoff'
                ? desktopText(locale, 'resources.handoff', { purpose: notice.purpose })
                : desktopText(locale, `resources.${notice.type}`)}
          </span>
        )}
        {data && status && (
          <>
            {data.groups.map(({ pool, used, total, holders, blocked }) => {
              const open = expanded[pool] ?? blocked
              const summary = (
                <>
                  <span className={styles.name}>
                    <span className={styles.heading}>{desktopText(locale, `resources.${pool}`)}</span>
                  </span>
                  <Capacity used={used} total={total} />
                </>
              )
              return (
                <div key={pool} className={styles.card}>
                  {holders.length ? (
                    <Toggle
                      type="button"
                      aria-expanded={open}
                      onClick={() => {
                        controls[pool] = !open
                      }}
                    >
                      <svg
                        aria-hidden="true"
                        width="12"
                        height="12"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2"
                      >
                        <path d={open ? 'M6 9l6 6 6-6' : 'M9 6l6 6-6 6'} />
                      </svg>
                      {summary}
                    </Toggle>
                  ) : (
                    <div className={styles.summary}>{summary}</div>
                  )}
                  {open && holders.map(holder)}
                </div>
              )
            })}
            {data.exclusive.map((row) => (
              <div key={row.id} className={styles.card}>
                <div className={styles.device}>
                  <span className={styles.name}>{row.resources.exclusive.join(', ')}</span>
                  <Capacity used={1} total={1} />
                </div>
                {holder(row)}
              </div>
            ))}
            <div className={styles.group}>
              <span className={styles.heading}>
                {desktopText(locale, 'resources.pending', { count: data.pending.length })}
              </span>
              {data.pending.map((row) => (
                <div key={row.id} className={styles.card}>
                  <div className={styles.pending}>
                    <span>{row.purpose}</span>
                    <div className={styles.details}>
                      <span className={styles.name}>{resourceNames(row.resources, locale)}</span>
                      <span>{resourceDuration(row.duration_seconds)}</span>
                    </div>
                  </div>
                </div>
              ))}
            </div>
            {!!status.external_devices.length && (
              <div className={styles.group}>
                <span>{desktopText(locale, 'resources.external')}</span>
                {status.external_devices.map((device) => (
                  <div key={device} className={styles.card}>
                    <div className={styles.device}>
                      <span className={styles.name}>{device}</span>
                      <Capacity used={1} total={1} />
                    </div>
                  </div>
                ))}
              </div>
            )}
            {status.observation_errors.map((message, index) => (
              <span key={index} className={styles.message}>
                {message}
              </span>
            ))}
          </>
        )}
      </div>
      {target && valid && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) confirm(null)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup
              className={dialog.confirmCard}
              onKeyDown={(event) => {
                event.stopPropagation()
                if (event.key === 'Escape' && !event.nativeEvent.isComposing) confirm(null)
              }}
            >
              <AlertDialog.Title className={dialog.confirmTitle}>
                {desktopText(locale, 'resources.confirm', { purpose: target.purpose })}
              </AlertDialog.Title>
              <AlertDialog.Description className={dialog.confirmText}>
                {desktopText(locale, 'resources.confirm_detail', {
                  resources: resourceNames(target.resources, locale),
                })}
              </AlertDialog.Description>
              <div className={dialog.confirmActions}>
                <AlertDialog.Close autoFocus className={dialog.cancel}>
                  {desktopText(locale, 'common.cancel')}
                </AlertDialog.Close>
                <Stop
                  type="button"
                  onClick={() => {
                    confirm(null)
                    void monitor.clear(target)
                  }}
                >
                  {desktopText(locale, 'resources.confirm_action')}
                </Stop>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </DesktopSidePanel>
  )
}
