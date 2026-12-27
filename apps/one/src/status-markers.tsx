import { createButton } from 'onyxia/pandacss'
import type { markerViewport } from './marker-viewport'
import { useContext, useLayoutEffect, useRef, type ReactNode } from 'react'
import { useSnapshot } from 'onyxia/valtio'
import type { AgentSession, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { markers } from './status-catalog'
import { statusStore } from './status-store'
import { suggestions } from './suggestion-settings'
import styles from './status-markers.style'

type Icon = (typeof markers)[keyof typeof markers]['icon']
const paths: Record<Icon, string> = {
  check: 'M20 6 9 17l-5-5',
  'message-square': 'M21 15a2 2 0 0 1-2 2H7l-5 5V5a2 2 0 0 1 2-2h15a2 2 0 0 1 2 2Z',
  compass: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM16 8l-2 6-6 2 2-6Z',
  minus: 'M5 12h14',
  hand: 'M7 12V5a1.5 1.5 0 0 1 3 0v6-8a1.5 1.5 0 0 1 3 0v8-7a1.5 1.5 0 0 1 3 0v8-5a1.5 1.5 0 0 1 3 0v8a7 7 0 0 1-12 5l-5-7a2 2 0 0 1 3-2l2 2',
  chat: 'M7.9 20A9 9 0 1 0 4 16.1L2 22Z',
  hourglass: 'M5 22h14M5 2h14M17 22v-4l-5-6-5 6v4M7 2v4l5 6 5-6V2',
  'circle-help':
    'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM9 9a3 3 0 1 1 4 3c-1 .5-1 1-1 2M12 17h.01',
  'x-bold': 'M6 6l12 12M18 6 6 18',
  eye: 'M2 12Q12-4 22 12 12 28 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z',
  ban: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM5 5l14 14',
  bug: 'M8 2l2 3m4 0 2-3M7 10a5 5 0 0 1 10 0M6 10h12v6a6 6 0 0 1-12 0ZM12 10v12M2 8l4 3m12 0 4-3M2 15h4m12 0h4M3 21l4-3m10 0 4 3',
  target:
    'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM18 12a6 6 0 1 1-12 0 6 6 0 1 1 12 0ZM14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z',
  'file-diff': 'M14 2H4v20h16V8ZM14 2v6h6M8 11h6m-3-3v6m-3 3h6',
  'rotate-cw': 'M21 12a9 9 0 1 1-2.64-6.36L21 8M21 3v5h-5',
  asterisk: 'M12 3v18M4 7l16 10M4 17 20 7',
}
export function MarkerIcon({ icon, size }: { icon: Icon; size: number }) {
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={icon === 'x-bold' ? 3 : 2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={paths[icon]} />
    </svg>
  )
}
export function useTurnMarker(client: WakuClient | null, task: AgentSession) {
  const locale = useContext(DesktopLanguage)
  const enabled = useSnapshot(suggestions.state).markers
  const turn = task.turns.at(-1)
  const verdict = useSnapshot(statusStore(client))[turn?.id ?? '']
  if (
    !enabled ||
    task.incognito ||
    task.boss_managed ||
    task.planning ||
    turn?.status !== 'completed' ||
    verdict?.session !== task.id ||
    verdict.generation !== (task.history_generation ?? 0) ||
    !verdict.sidebar
  )
    return
  const marker = markers[verdict.sidebar]
  return { ...marker, title: desktopText(locale, marker.label) }
}
export function StatusFooter({
  client,
  task,
  turn,
  children,
  measurement,
}: {
  client: WakuClient | null
  task: AgentSession
  turn?: string | null
  measurement?: { index: number; viewport: ReturnType<typeof markerViewport> }
  children: ReactNode
}) {
  const locale = useContext(DesktopLanguage)
  const choices = useSnapshot(suggestions.state)
  const verdict = useSnapshot(statusStore(client))[turn ?? '']
  const footer = useRef<HTMLDivElement | null>(null)
  const index = measurement?.index
  const viewport = measurement?.viewport
  useLayoutEffect(() => {
    const element = footer.current
    const row = element?.parentElement
    if (!element || !row || !turn || index === undefined || !viewport || !verdict) return
    const measure = () => {
      const bounds = element.getBoundingClientRect()
      if (bounds.height > 0)
        viewport.measure(turn, index, bounds.top - row.getBoundingClientRect().top)
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(row)
    return () => observer.disconnect()
  }, [turn, index, viewport, !!verdict, choices.markers])
  if (!turn || !choices.markers || task.incognito || task.planning || task.boss_managed)
    return <>{children}</>
  const visible =
    verdict?.session === task.id && verdict.generation === (task.history_generation ?? 0)
      ? choices.disabled.includes('run-tests')
        ? verdict.withoutCheck
        : verdict.visible
      : []
  return (
    <div ref={footer} className={styles.footer}>
      {visible.length > 0 && (
        <div
          className={styles.strip}
          role="group"
          aria-label={desktopText(locale, 'jev.status_markers_title')}
          tabIndex={0}
          onKeyDown={(event) => {
            if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return
            const el = event.currentTarget
            const x =
              event.key === 'ArrowLeft'
                ? el.scrollLeft - 80
                : event.key === 'ArrowRight'
                  ? el.scrollLeft + 80
                  : event.key === 'Home'
                    ? 0
                    : event.key === 'End'
                      ? el.scrollWidth
                      : null
            if (x === null) return
            event.stopPropagation()
            event.preventDefault()
            el.scrollLeft = Math.max(0, Math.min(x, el.scrollWidth - el.clientWidth))
          }}
        >
          <MarkerChips visible={visible} />
        </div>
      )}
      <div className={styles.actions}>{children}</div>
    </div>
  )
}

type Chips = readonly { id: keyof typeof markers; score: number }[]
function MarkerChips({ visible }: { visible: Chips }) {
  const locale = useContext(DesktopLanguage)
  return (
    <>
      {' '}
      {visible.map(({ id, score }) => {
        const marker = markers[id]
        return (
          <span className={styles.marker} data-tone={marker.tone} key={id}>
            <MarkerIcon icon={marker.icon} size={11} />
            {desktopText(locale, marker.label)}
            <span className={styles.score}>{Math.round(score * 100)}%</span>
          </span>
        )
      })}
    </>
  )
}

const Pill = createButton(() => styles.pill)
export function FloatingStatus({
  client,
  task,
  turn,
  composer = false,
}: {
  client: WakuClient | null
  task: AgentSession
  turn?: string
  composer?: boolean
}) {
  const choices = useSnapshot(suggestions.state)
  const store = statusStore(client)
  const verdict = useSnapshot(store)[turn ?? '']
  const live =
    turn &&
    choices.markers &&
    verdict?.session === task.id &&
    verdict.generation === (task.history_generation ?? 0) &&
    !task.incognito &&
    !task.boss_managed &&
    !task.planning
      ? store[turn]?.float
      : undefined
  useLayoutEffect(() => {
    if (!composer || !live) return
    live.composer = true
    return () => {
      live.composer = false
    }
  }, [composer, live])
  if (!live || !verdict?.float.visible || verdict.float.composer !== composer) return null
  const visible = choices.disabled.includes('run-tests') ? verdict.withoutCheck : verdict.visible
  if (!visible.length) return null
  const pill = (
    <Pill
      type="button"
      onClick={(event) => {
        event.stopPropagation()
        if (live.composer === composer) live.reveal?.()
      }}
    >
      <MarkerChips visible={visible} />
    </Pill>
  )
  return composer ? (
    pill
  ) : (
    <div className={styles.overlay}>
      <div className={styles.inset}>{pill}</div>
    </div>
  )
}
