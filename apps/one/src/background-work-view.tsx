import { useContext, useEffect, useState, useSyncExternalStore } from 'react'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { DesktopLanguage, desktopText, requestText, type DesktopLocale } from './desktop-language'
import {
  workId,
  workLive,
  canStop,
  elapsedWork,
  renderWorkOutput,
  type BackgroundWork,
  type WorkItem,
} from './background-work'
import type { createLiveRuntimeStore } from './live-runtime-store'
import { GitActionIcon } from './git-action-icon'
import { SurfaceStrip } from './surface-chooser'
import { DesktopSidePanel } from './desktop-side-panel'
import styles from './background-work-view.style'

const empty: readonly WorkItem[] = []
const noItems = () => empty
const noSubscription = () => () => {}
const Select = createButton(() => styles.select)
const Stop = createButton(() => styles.stop)
const Collapsed = createButton(() => styles.collapsed)

export function useWorkItems(work: BackgroundWork | null | undefined, summary = false) {
  return useSyncExternalStore(
    work?.subscribe ?? noSubscription,
    (summary ? work?.getSummary : work?.getSnapshot) ?? noItems,
  )
}

export function workSummary(items: readonly WorkItem[], locale: DesktopLocale) {
  const live = items.filter(workLive)
  const agents = live.filter((item) => item.key.kind === 'subagent').length
  const count = live.length - agents
  return [
    count &&
      desktopText(
        locale,
        count === 1 ? 'background.process_count_one' : 'background.process_count',
        { count },
      ),
    agents &&
      desktopText(locale, agents === 1 ? 'background.agent_count_one' : 'background.agent_count', {
        count: agents,
      }),
  ]
    .filter(Boolean)
    .join(' · ')
}

function Kind({ agent }: { agent: boolean }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {agent ? (
        <>
          <path d="M12 8V4H8M2 14h2m16 0h2M9 13v2m6-2v2" />
          <rect x="4" y="8" width="16" height="12" rx="2" />
        </>
      ) : (
        <>
          <rect x="3" y="3" width="18" height="18" rx="2" />
          <path d="m7 8 4 4-4 4m6 0h4" />
        </>
      )}
    </svg>
  )
}
function Status({ item }: { item: WorkItem }) {
  if (item.status === 'stopping' || item.status === 'stopped') return <StopIcon />
  if (item.status === 'lost')
    return (
      <svg
        width="12"
        height="12"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        aria-hidden="true"
      >
        <path d="M12 3 2 21h20L12 3Zm0 6v5m0 2v2" />
      </svg>
    )
  return (
    <GitActionIcon
      size={12}
      name={workLive(item) ? 'loading' : item.status === 'completed' ? 'check' : 'close'}
    />
  )
}
function StopIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <rect x="4" y="4" width="16" height="16" rx="2" />
    </svg>
  )
}
function workTitle(item: WorkItem, locale: DesktopLocale) {
  return requestText(locale, item.titleI18n, item.title).replace(/\s+/g, ' ').trim()
}
function StopWork({
  item,
  work,
  compact,
}: {
  item: WorkItem
  work: BackgroundWork
  compact?: boolean
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <Stop
      type="button"
      data-compact={!!compact}
      aria-label={desktopText(locale, 'background.stop_named', { name: workTitle(item, locale) })}
      onClick={() => void work.stop(item)}
    >
      <StopIcon />
      {!compact && desktopText(locale, 'background.stop')}
    </Stop>
  )
}
export function WorkSections({
  items,
  work,
  open,
}: {
  items: readonly WorkItem[]
  work: BackgroundWork
  open(item: WorkItem): void
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <>
      {[false, true].map((agent) => {
        const rows = items.filter((item) => (item.key.kind === 'subagent') === agent)
        if (!rows.length) return null
        return (
          <div key={String(agent)} className={styles.section}>
            <div className={styles.heading}>
              {desktopText(locale, agent ? 'background.agents' : 'background.processes')}
            </div>
            {rows.map((item) => (
              <div key={workId(item.key)} className={styles.row}>
                <Select
                  type="button"
                  data-agent={agent}
                  aria-label={
                    workTitle(item, locale) +
                    ' · ' +
                    desktopText(locale, `background.status.${item.status}`)
                  }
                  onClick={() => open(item)}
                >
                  <Kind agent={agent} />
                  <span className={styles.title}>{workTitle(item, locale)}</span>
                  {agent &&
                    item.status !== 'lost' &&
                    item.status !== 'stopped' &&
                    item.status !== 'stopping' && <Status item={item} />}
                </Select>
                {canStop(item) && <StopWork compact item={item} work={work} />}
              </div>
            ))}
          </div>
        )
      })}
    </>
  )
}

function Details({ item }: { item: WorkItem }) {
  const locale = useContext(DesktopLanguage)
  const [output, setOutput] = useState('')
  useEffect(() => setOutput(renderWorkOutput(item.output ?? '')), [item.output])
  const fields = [
    [item.key.kind === 'subagent' ? 'background.prompt' : 'background.command', item.command],
    ['background.cwd', item.cwd],
    ['background.role', item.role],
    ['background.model', item.model],
    ['background.latest_update', item.detail],
    ['background.exit_code', item.exitCode?.toString()],
  ] as const
  return (
    <>
      {fields.map(([key, value]) =>
        value ? (
          <div key={key} className={styles.field}>
            <span className={styles.muted}>{desktopText(locale, key)}</span>
            <span className={styles.text} style={{ userSelect: 'text' }}>
              {value}
            </span>
          </div>
        ) : null,
      )}
      <div className={styles.field}>
        <div className={styles.muted}>
          {desktopText(locale, 'background.output')}
          {item.outputTruncated && ' · ' + desktopText(locale, 'background.output_truncated')}
        </div>
        <pre tabIndex={0} className={styles.output} style={{ userSelect: 'text' }}>
          {output || desktopText(locale, 'background.no_output')}
        </pre>
      </div>
    </>
  )
}

export function BackgroundPanel({
  runtime,
  taskId,
  runtimeId,
  expanded,
  expand,
}: {
  runtime: ReturnType<typeof createLiveRuntimeStore>
  taskId?: string
  runtimeId: string
  expanded: string
  expand(item: WorkItem): void
}) {
  const { work: source } = useSnapshot(runtime)
  const work = source && source.taskId === taskId && source.runtimeId === runtimeId ? source : null
  const items = useWorkItems(work)
  const locale = useContext(DesktopLanguage)
  const [now, setNow] = useState(Date.now)
  const live = items.some(workLive)
  useEffect(() => {
    if (live) {
      const timer = setInterval(() => setNow(Date.now()), 1000)
      return () => clearInterval(timer)
    }
  }, [live])
  const active = items.find((item) => workId(item.key) === expanded) ?? items[0]
  const exited = items.find((item) => !workLive(item) && item.key.kind !== 'subagent')
  return (
    <DesktopSidePanel
      surface="background"
      aria-label={desktopText(locale, 'background.title')}
      className={styles.panel}
    >
      <SurfaceStrip focusActive />
      <div className={styles.list}>
        {!active && (
          <div role="status" className={styles.muted}>
            {desktopText(locale, 'background.unavailable')}
          </div>
        )}
        {work &&
          items.map((item) => {
            const header = (
              <>
                {items.length > 1 && (
                  <svg
                    width="11"
                    height="11"
                    viewBox="0 0 24 24"
                    stroke="currentColor"
                    fill="none"
                    strokeWidth="2"
                    aria-hidden="true"
                  >
                    <path d={item === active ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
                  </svg>
                )}
                <Kind agent={item.key.kind === 'subagent'} />
                <span className={styles.info}>
                  <span className={styles.title}>{workTitle(item, locale)}</span>
                  <span className={styles.status} data-status={item.status}>
                    <Status item={item} />
                    {desktopText(locale, `background.status.${item.status}`)} ·{' '}
                    {elapsedWork(item, now)}
                  </span>
                </span>
              </>
            )
            return (
              <div key={workId(item.key)}>
                {item === exited && (
                  <div className={styles.exited}>
                    {desktopText(locale, 'background.exited_processes')}
                  </div>
                )}
                <div className={styles.card}>
                  {item === active ? (
                    <>
                      <div className={styles.header}>
                        {header}
                        {canStop(item) && <StopWork work={work} item={item} />}
                      </div>
                      <Details item={item} />
                    </>
                  ) : (
                    <Collapsed type="button" onClick={() => expand(item)}>
                      {header}
                    </Collapsed>
                  )}
                </div>
              </div>
            )
          })}
      </div>
    </DesktopSidePanel>
  )
}
