import { useDesktopMenuCommand } from './desktop-menu-command'
import dialog from './archive-dialog.style'
import { One } from 'one'
import { useSnapshot, proxy } from 'onyxia/valtio'
import { creditSummary, accountLinks, planMeter, resetLabel } from './plan-usage'
import type { AgentSession, WakuClient } from '@waku/client'
import { AlertDialog, Popover, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import {
  compactContext,
  reservedCompact,
  supportsCompact,
  type CompactTarget,
} from './compact-context'
import { waitDeadline } from './compaction-wait'
import type { LiveTranscript } from './live-transcript'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { usageShortcuts } from './file-shortcuts'
import { shortcutLabel } from './shortcut-sequence'
import { contextDisplay, meterColor, ringPath } from './usage-display'
import styles from './usage-meter.style'

const unavailable = proxy({ redeeming: false, usage: null, loading: false, error: null })
const Action = createButton(() => styles.action)

function Bar({ percent }: { percent: number }) {
  const width = percent > 0 ? Math.max(1.5, Math.min(100, percent)) : 0
  return (
    <div className={styles.track}>
      <div style={{ height: '100%', width: width + '%', background: meterColor(percent) }} />
    </div>
  )
}

export function UsageMeter({
  allowAccountReset,
  client,
  task,
  live,
  target,
  blocked,
  restoreFocus: restoreComposer,
  toggleCommand,
  onError,
}: {
  allowAccountReset: boolean
  client: WakuClient | null
  task: AgentSession
  live: LiveTranscript | null
  target: CompactTarget | null
  blocked: boolean
  restoreFocus: () => void
  toggleCommand: RefObject<((restore?: () => void) => void) | null>
  onError: (message: string) => void
}) {
  const [shortcut, setShortcut] = useState('')
  const [open, setOpen] = useState(false)
  const [supported, setSupported] = useState(false)
  const [now, setNow] = useState(0)
  const active = live?.session.id === task.id ? live : null
  const session = active?.session ?? task
  const { percent, value } = contextDisplay(session.context_usage)
  const path = ringPath(percent)
  const provider = session.provider
  const meter = client ? planMeter(client, provider) : null
  const { usage, loading, error, redeeming } = useSnapshot(meter?.state ?? unavailable)
  const [confirmation, setConfirmation] = useState<typeof meter>(null)
  const credits = provider === 'codex' && allowAccountReset && target ? usage?.resetCredits : null
  const confirming =
    !!confirmation && confirmation === meter && !!credits && credits.availableCount > 0 && !blocked
  const origin = useRef<(() => void) | null>(null)
  function restoreFocus() {
    const restore = origin.current ?? restoreComposer
    origin.current = null
    restore()
  }
  useLayoutEffect(() => {
    if (blocked) origin.current = null
    if (blocked || confirming) return
    toggleCommand.current = (restore) => {
      origin.current = restore ?? null
      setOpen(value => !value)
    }
    return () => { toggleCommand.current = null }
  }, [blocked, confirming, toggleCommand])
  useDesktopMenuCommand('usagePanel', !blocked && !confirming, () => setOpen(value => !value), open)
  useEffect(() => {
    if (!confirming) setConfirmation(null)
  }, [confirming])
  const [clock, setClock] = useState(() => Math.floor(Date.now() / 1000))
  const link = accountLinks[provider]
  const heading = 'Plan usage limits' + (usage?.planLabel ? ' · ' + usage.planLabel : '')
  useEffect(() => {
    if (!meter) return
    void meter.refresh()
    const timer = setInterval(() => void meter.refresh(), 10000)
    return () => clearInterval(timer)
  }, [meter])
  useEffect(() => {
    if (!open) return
    meter?.invalidate()
    void meter?.refresh()
    const tick = () => setClock(Math.floor(Date.now() / 1000))
    tick()
    const timer = setInterval(tick, 10000)
    return () => clearInterval(timer)
  }, [meter, open])
  const title = error
    ? 'Usage refresh failed: ' + error
    : percent == null
      ? 'Usage' + shortcut
      : `Context window ${percent.toFixed(0)}% used${shortcut}`
  const wait = active?.compactionWait
  const deadline = waitDeadline(wait, session.turns.at(-1)?.id)
  const hint = wait?.prompt?.likely
    ? 'Context likely compacted — an unusually long wait was followed by a large drop in context usage.'
    : deadline != null && now >= deadline
      ? 'Context is nearly full and the provider is taking unusually long to respond. It may be compacting.'
      : null

  useEffect(() => {
    if (blocked || confirming) {
      setOpen(false)
      return
    }
    const keys = usageShortcuts(desktopShortcutProfile())
    setShortcut(keys.shortcut ? ' (' + shortcutLabel(keys.shortcut) + ')' : '')
    const toggle = (raw: Event) => {
      const event = raw as KeyboardEvent
      const action = keys.match(event)
      if (!action) return
      event.preventDefault()
      if (action === 'prefix') return
      setOpen((previous) => !previous)
    }
    document.addEventListener('keydown', toggle)
    window.addEventListener('blur', keys.reset)
    return () => {
      document.removeEventListener('keydown', toggle)
      window.removeEventListener('blur', keys.reset)
    }
  }, [blocked, confirming])
  useEffect(() => {
    if (!open || deadline == null) return
    setNow(performance.now())
    const timer = setTimeout(
      () => setNow(performance.now()),
      Math.max(0, Math.ceil(deadline - performance.now())),
    )
    return () => clearTimeout(timer)
  }, [open, deadline])
  useEffect(() => {
    setSupported(false)
    if (!open || !target || reservedCompact(target.task)) return
    let current = true
    void supportsCompact(target).then(
      (ok) => {
        if (current && target.current()) setSupported(ok)
      },
      () => {},
    )
    return () => {
      current = false
    }
  }, [open, target?.client, target?.cwd, target?.task.provider, target?.task.model])

  function compact(selected: CompactTarget) {
    setOpen(false)
    void compactContext(selected).catch((cause) => {
      if (selected.current())
        onError(cause instanceof Error ? cause.message : 'Could not compact context.')
    })
  }
  return (
    <div className={styles.footer}>
      <Popover.Root
        open={open}
        onOpenChange={setOpen}
        onOpenChangeComplete={(visible) => {
          if (!visible && !blocked && !confirming) restoreFocus()
        }}
      >
        <Tooltip.Root>
          <Tooltip.Trigger
            render={<Popover.Trigger className={styles.trigger} aria-label={title} />}
          >
            <svg
              width="13"
              height="13"
              viewBox="0 0 13 13"
              fill="none"
              strokeWidth="2.5"
              aria-hidden="true"
            >
              <circle cx="6.5" cy="6.5" r="5.25" stroke="var(--hairline)" />
              {path && <path d={path} stroke={meterColor(percent ?? 0)} />}
            </svg>
          </Tooltip.Trigger>
          <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
            {title}
          </Tooltip.Popup>
        </Tooltip.Root>
        {open && (
          <Popover.Popup
            className={styles.panel}
            side="top"
            align="end"
            sideOffset={6}
            aria-label="Usage"
          >
            {hint && <div className={styles.secondary}>{hint}</div>}
            <div className={styles.group}>
              <div className={styles.row}>
                <span className={styles.label}>Context window</span>
                <span className={styles.muted}>{value}</span>
              </div>
              <Bar percent={percent ?? 0} />
            </div>
            {target && (reservedCompact(target.task) || supported) && (
              <Tooltip.Root>
                <Tooltip.Trigger render={<Action type="button" onClick={() => compact(target)} />}>
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    className={styles.secondary}
                    aria-hidden="true"
                  >
                    <path d="M8 3v3a2 2 0 0 1-2 2H3 M21 8h-3a2 2 0 0 1-2-2V3 M3 16h3a2 2 0 0 1 2 2v3 M16 21v-3a2 2 0 0 1 2-2h3" />
                  </svg>
                  Compact context
                </Tooltip.Trigger>
                <Tooltip.Popup className={styles.tooltip}>
                  Compact the conversation context
                </Tooltip.Popup>
              </Tooltip.Root>
            )}
            {(usage || error || loading) && <div className={styles.divider} />}
            {usage ? (
              <>
                {link ? (
                  <Tooltip.Root>
                    <Tooltip.Trigger
                      className={styles.link}
                      onClick={() => {
                        void One.Linking.open(link).catch(() =>
                          onError('Could not open account settings.'),
                        )
                      }}
                    >
                      <span className={styles.label}>{heading}</span>
                      <svg width="10" height="10" viewBox="0 0 56 56" aria-hidden="true">
                        <path
                          fill="currentColor"
                          d="M49.762 28c0-.586-.234-1.125-.703-1.57L33.543 10.938c-.516-.516-1.031-.704-1.594-.704c-1.148 0-2.039.844-2.039 2.016c0 .563.188 1.101.563 1.477l5.25 5.343l7.898 7.196l-5.672-.352H8.301c-1.195 0-2.063.867-2.063 2.086s.867 2.086 2.063 2.086h29.648l5.696-.352l-7.922 7.196l-5.25 5.343c-.375.352-.563.914-.563 1.477c0 1.172.89 2.016 2.04 2.016c.562 0 1.054-.211 1.523-.657L49.059 29.57c.469-.445.703-.984.703-1.57"
                        />
                      </svg>
                    </Tooltip.Trigger>
                    <Tooltip.Popup className={styles.tooltip}>
                      Open the account's usage settings
                    </Tooltip.Popup>
                  </Tooltip.Root>
                ) : (
                  <span className={styles.muted}>{heading}</span>
                )}
                {usage.windows.map((item, index) => (
                  <div className={styles.group} key={index}>
                    <div className={styles.row}>
                      <span className={styles.label}>{item.label}</span>
                      {item.resetsAt != null && (
                        <span className={styles.muted}>{resetLabel(item.resetsAt, clock)}</span>
                      )}
                      <span className={styles.secondary}>{item.percent.toFixed(0)}%</span>
                    </div>
                    <Bar percent={item.percent} />
                  </div>
                ))}
                {credits && credits.availableCount > 0 && (
                  <div className={styles.group}>
                    <span className={styles.muted}>
                      {creditSummary(credits.availableCount, credits.nextExpiresAt)}
                    </span>
                    <Tooltip.Root>
                      <Tooltip.Trigger
                        render={
                          <Action
                            type="button"
                            disabled={redeeming}
                            onClick={() => {
                              setOpen(false)
                              setConfirmation(meter)
                            }}
                          />
                        }
                      >
                        <ResetIcon size={12} />
                        Use reset
                      </Tooltip.Trigger>
                      <Tooltip.Popup className={styles.tooltip}>
                        Spend a banked reset to clear the 5-hour and weekly limits
                      </Tooltip.Popup>
                    </Tooltip.Root>
                  </div>
                )}
              </>
            ) : loading ? (
              <div className={styles.loading} role="status" aria-label="Loading plan usage limits">
                <div className={styles.placeholder} style={{ width: '132px' }} />
                {[96, 120].map((width) => (
                  <div className={styles.group} key={width}>
                    <div className={styles.row}>
                      <div className={styles.placeholder} style={{ width: width + 'px' }} />
                      <div className={styles.label} />
                      <div className={styles.placeholder} style={{ width: '64px' }} />
                    </div>
                    <Bar percent={0} />
                  </div>
                ))}
              </div>
            ) : error ? (
              <div className={styles.group}>
                <span className={styles.muted}>{heading}</span>
                <span className={styles.secondary}>Unavailable — {error}</span>
              </div>
            ) : null}
          </Popover.Popup>
        )}
      </Popover.Root>
      {confirming && target && confirmation && (
        <AlertDialog.Root
          open
          onOpenChange={(visible) => {
            if (!visible) {
              setConfirmation(null)
              restoreFocus()
            }
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>Use a reset credit?</AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  This redeems one banked reset on your Codex account, clearing the current 5-hour
                  and weekly limits. Your weekly reset date moves to a week from redemption. This
                  cannot be undone.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  disabled={redeeming}
                  onClick={() => {
                    setConfirmation(null)
                    restoreFocus()
                    if (!target.current()) return
                    void confirmation.redeem().then((message) => {
                      if (message) target.notify(message)
                    })
                  }}
                >
                  <ResetIcon size={15} />
                  Use reset
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  onClick={() => {
                    setConfirmation(null)
                    restoreFocus()
                  }}
                >
                  <svg
                    width="15"
                    height="15"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    aria-hidden="true"
                  >
                    <path d="m6 6 12 12M18 6 6 18" />
                  </svg>
                  Cancel
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </div>
  )
}

function ResetIcon({ size }: { size: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8 M21 3v5h-5" />
    </svg>
  )
}
