import { createContext, useContext, useEffect, useMemo, type ReactNode } from 'react'
import { Tooltip } from 'one/ui'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { DesktopLanguage, desktopText } from './desktop-language'
import { appearanceIcons as icons } from './appearance-icons'
import { briefingReply, type ManualBriefing, type Reply } from './manual-briefing'
import type { TranscriptRow } from './transcript-rows'
import type { WakuClient } from '@waku/client'
import transcript from './transcript-view.style'
import styles from './briefing-controls.style'

export const Briefings = createContext<{
  controller: ManualBriefing
  taskId?: string
  client: WakuClient | null
  scope: string
} | null>(null)
const empty = proxy({
  pending: {} as Record<string, boolean>,
  generated: {} as Record<string, boolean>,
  latest: '',
})

export function useTranscriptBriefings(
  client: WakuClient | null,
  id: string,
  rows: TranscriptRow[],
  hasMoreAfter: boolean,
) {
  const value = useContext(Briefings)
  const current = value?.client === client && value?.taskId === id ? value : null
  useEffect(() => {
    if (!current) return
    const last = hasMoreAfter
      ? undefined
      : rows.findLast(
          (row) =>
            row.kind === 'message' &&
            row.message.role === 'assistant' &&
            !row.message.streaming &&
            !row.message.hidden,
        )
    current.controller.select(last ? briefingReply(last) : null)
    return () => current.controller.select(null)
  }, [current, rows, hasMoreAfter])
  return current
}

export function useBriefingCommand() {
  const context = useContext(Briefings)
  const state = useSnapshot(context?.controller.state ?? empty)
  const id = state.latest
  const pending = !!state.pending[JSON.stringify([context?.scope, id])]
  return useMemo(
    () => (context && id ? { id, pending, controller: context.controller } : null),
    [context, id, pending],
  )
}

function Action({
  label,
  run,
  disabled,
  className,
  children,
}: {
  label: string
  run(): void
  disabled?: boolean
  className: string
  children: ReactNode
}) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger className={className} aria-label={label} disabled={disabled} onClick={run}>
        {children}
      </Tooltip.Trigger>
      <Tooltip.Popup className={transcript.tooltip} side="bottom" sideOffset={6}>
        {label}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

export function BriefingFooter({
  controller,
  scope,
  reply,
  children,
}: {
  controller: ManualBriefing
  scope: string
  reply: Reply
  children: ReactNode
}) {
  const locale = useContext(DesktopLanguage)
  const state = useSnapshot(controller.state)
  const key = JSON.stringify([scope, reply.id])
  const generated = state.generated[key]
  const run = () => {
    if (controller.keyFor(reply.id) === key) void controller.request(reply)
  }
  if (state.pending[key])
    return (
      <>
        <Action
          className={styles.pending}
          label={desktopText(locale, 'session.voice_briefing_cancel')}
          run={run}
        >
          <span className={styles.spin}>{icons.running(14)}</span>
          {desktopText(locale, 'session.voice_briefing_generating')}
        </Action>
        {children}
      </>
    )
  return (
    <>
      {children}
      <Action
        className={transcript.copyButton()}
        label={desktopText(
          locale,
          generated ? 'session.voice_briefing_generated' : 'session.voice_briefing_generate',
        )}
        run={run}
      >
        {generated ? icons.headphonesGenerated(14) : icons.headphones(14)}
      </Action>
    </>
  )
}

function Transport({ controller }: { controller: ManualBriefing }) {
  const { active, paused, remaining, waiting } = useSnapshot(controller.transport)
  if (!active && !waiting) return null
  return (
    <div className={styles.controls}>
      <Action
        className={styles.transport}
        disabled={!active}
        label="Restart briefing"
        run={controller.restart}
      >
        {icons.restartAudio(12)}
      </Action>
      <Action
        className={styles.transport}
        disabled={!active}
        label={active && !paused ? 'Pause' : 'Resume'}
        run={controller.toggle}
      >
        {active && !paused ? icons.pauseAudio(12) : icons.run(12)}
      </Action>
      <Action className={styles.transport} label="Skip briefing" run={controller.skip}>
        {icons.skipAudio(12)}
      </Action>
      {active && (
        <span className={styles.remaining}>
          {String(Math.floor(remaining / 60)).padStart(2, '0')}:
          {String(remaining % 60).padStart(2, '0')}
        </span>
      )}
    </div>
  )
}
export function BriefingControls() {
  const context = useContext(Briefings)
  return context ? <Transport controller={context.controller} /> : null
}
