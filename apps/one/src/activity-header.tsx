import {
  activityActionLabel,
  activityPreview,
  activityRowDetail,
  type ActivityItem,
} from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { useContext, useSyncExternalStore, type ReactNode } from 'react'
import type { BackgroundWork, WorkItem } from './background-work'
import { DesktopLanguage, desktopText } from './desktop-language'
import styles from './activity-header.style'

const WorkButton = createButton(() => styles.work)

export function ActivityWorkBadge({
  work,
  sourceId,
  open,
}: {
  work: BackgroundWork
  sourceId: string
  open(runtimeId: string, item: WorkItem): void
}) {
  const locale = useContext(DesktopLanguage)
  const item = useSyncExternalStore(work.subscribe, () => work.forActivity(sourceId))
  if (!item) return null
  const label = desktopText(locale, `background.status.${item.status}`)
  return (
    <WorkButton
      type="button"
      data-status={item.status}
      aria-label={item.title + ' · ' + label}
      onMouseDown={(event) => event.stopPropagation()}
      onClick={(event) => {
        event.stopPropagation()
        if (work.forActivity(sourceId) === item) open(work.runtimeId, item)
      }}
    >
      {label}
    </WorkButton>
  )
}

const FoldButton = createButton(() => styles.foldButton)
const GroupButton = createButton(() => styles.group)
const LinkedButton = createButton(() => styles.linkedToggle)
const ItemButton = createButton(() => styles.toggle)

const search = 'M21 21l-5-5 M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0'
const paths = {
  reasoning: 'M12 2Q13 11 22 12Q13 13 12 22Q11 13 2 12Q11 11 12 2Z',
  command: 'M4 5l7 7-7 7M13 19h7',
  fileChange: 'M3 21l4-1L21 6l-3-3L4 17Z M15 6l3 3',
  fileRead: 'M5 2h9l5 5v15H5Z M14 2v6h5',
  fileSearch: search,
  search,
  fileList: 'M2 5h7l2 2h11v13H2Z',
  plan: 'M3 6h1m4 0h13M3 12h1m4 0h13M3 18h1m4 0h13',
  tool: 'M14 6l4 4 4-4a6 6 0 0 1-8 8l-7 7a3 3 0 0 1-4-4l7-7a6 6 0 0 1 8-8Z',
  projectMap: 'M3 3h7v7H3ZM14 3h7v7h-7ZM3 14h7v7H3ZM14 14h7v7h-7Z',
  bot: 'M4 7h16v13H4ZM12 7V3H9M1 13h3m16 0h3M9 12v2m6-2v2',
  down: 'm6 9 6 6 6-6',
  right: 'm9 6 6 6-6 6',
  failed: 'M5 5l14 14M19 5 5 19',
}
function Icon({ name, size = 10 }: { name: keyof typeof paths; size?: number }) {
  return (
    <svg
      aria-hidden="true"
      className={name === 'failed' ? styles.failed : styles.icon}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      stroke="currentColor"
      fill="none"
      strokeWidth={name === 'failed' ? 3 : 2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={paths[name]} />
    </svg>
  )
}

type Props = { open: boolean; onToggle: () => void; children: ReactNode }
export function ActivityGroupHeader({ open, onToggle, children }: Props) {
  return (
    <GroupButton type="button" aria-expanded={open} onClick={onToggle}>
      <span className={styles.detail}>{children}</span>
      <Icon name={open ? 'down' : 'right'} />
    </GroupButton>
  )
}

export function ActivityHeader({
  activity,
  linked,
  expandable,
  open,
  onToggle,
  children,
}: Props & { activity: ActivityItem; linked: boolean; expandable: boolean }) {
  const tool = activity.tool_name
    ?.trim()
    .toLowerCase()
    .replace(/[- ]/g, '_')
    .split(/__|[:./]/)
    .at(-1)
    ?.replaceAll('_', '')
  const delegate =
    tool && ['task', 'subagent', 'spawnagent', 'goddarddelegate', 'wakudelegate'].includes(tool)
  const action = activity.kind === 'projectMap' ? 'project map' : activityActionLabel(activity)
  const detail = activityRowDetail(activity) || activityPreview(activity)
  const label = (
    <>
      <Icon name={delegate ? 'bot' : activity.kind} size={12} />
      <span className={styles.action}>{action}</span>
      {!linked && detail && <span className={styles.itemDetail}>{detail}</span>}
    </>
  )
  const Toggle = linked ? LinkedButton : ItemButton
  return (
    <div className={styles.row}>
      {expandable ? (
        <Toggle
          type="button"
          aria-expanded={open}
          aria-label={linked && detail ? action + ' ' + detail : undefined}
          onClick={onToggle}
        >
          {label}
          <Icon name={open ? 'down' : 'right'} />
        </Toggle>
      ) : (
        <div className={linked ? styles.linkedLabel : styles.label}>{label}</div>
      )}
      {children}
      {!expandable &&
        !activity.reasoning &&
        (activity.failed ? (
          <span role="img" aria-label="Failed">
            <Icon name="failed" />
          </span>
        ) : (
          !activity.complete && <span role="img" aria-label="Running" className={styles.running} />
        ))}
    </div>
  )
}

export function TurnFoldHeader({ open, onToggle, children }: Props) {
  return (
    <div className={styles.fold}>
      <div className={styles.divider} />
      <FoldButton type="button" aria-expanded={open} onClick={onToggle}>
        {children}
        <Icon name={open ? 'down' : 'right'} size={11.5} />
      </FoldButton>
      <div className={styles.divider} />
    </div>
  )
}
