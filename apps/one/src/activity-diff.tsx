import { DesktopLanguage, desktopText } from './desktop-language'
import { DiffCodeRow } from './diff-code-row'
import { activityFileChangeStats, type ActivityItem, type ActivityFileChange } from '@waku/client'
import { useContext, useMemo } from 'react'
import { Tooltip } from 'one/ui'
import { activityDiffRows } from './diff-presentation'
import { activityFileTarget } from './file-finder-links'
import styles from './activity-diff.style'
import transcript from './transcript-view.style'

type FileActions = { root?: string | null; open?: (target: string) => void }

function OpenFile({ path, root, open }: FileActions & { path: string }) {
  const label = desktopText(useContext(DesktopLanguage), 'activity.open_file')
  const target = root && activityFileTarget(root, path)
  if (!target || !open) return null
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.open}
        aria-label={label + ' ' + path}
        onClick={(event) => {
          event.stopPropagation()
          open(target)
        }}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinejoin="round"
          strokeLinecap="round"
          fill="none"
          aria-hidden="true"
        >
          <path d="M5 11V4a2 2 0 0 1 2-2h7l6 6v12a2 2 0 0 1-2 2h-6M14 2v6h6M12 13l-8 8m0-6v6h6" />
        </svg>
      </Tooltip.Trigger>
      <Tooltip.Popup className={transcript.tooltip} side="top">
        {label}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

export function ActivityFileActions({
  activity,
  root,
  open,
}: FileActions & { activity: ActivityItem }) {
  const stats = activityFileChangeStats(activity)
  return (
    <>
      {stats && (
        <>
          <span className={styles.additions}>+{stats.additions}</span>
          <span className={styles.deletions}>-{stats.deletions}</span>
        </>
      )}
      {activity.file_changes?.length === 1 && (
        <OpenFile path={activity.file_changes[0]!.path} root={root} open={open} />
      )}
    </>
  )
}

export function ActivityDiff({
  changes,
  root,
  open,
}: FileActions & { changes: ActivityFileChange[] }) {
  const locale = useContext(DesktopLanguage)
  const { files, showHeaders, note } = useMemo(
    () => activityDiffRows(changes, locale),
    [changes, locale],
  )
  if (!files.length) return null
  return (
    <div
      className={styles.body}
      tabIndex={0}
      aria-label={desktopText(locale, 'diff.changed_files')}
    >
      {files.map(({ change, lines }, fileIndex) => {
        return (
          <div key={fileIndex}>
            {showHeaders && (
              <div className={styles.file}>
                <span className={styles.filePath}>{change.path}</span>
                <span className={styles.additions}>+{change.additions ?? 0}</span>
                <span className={styles.deletions}>-{change.deletions ?? 0}</span>
                <OpenFile path={change.path} root={root} open={open} />
              </div>
            )}
            {lines.map((line, index) =>
              line.kind === 'gap' || line.kind === 'hunk' ? (
                <DiffBreak
                  key={index}
                  {...(line.kind === 'gap'
                    ? { count: line.hiddenLines ?? 0 }
                    : { label: line.text })}
                />
              ) : (
                <DiffCodeRow key={index} line={line} markerFallback />
              ),
            )}
          </div>
        )
      })}
      {note && <div className={styles.note}>{note}</div>}
    </div>
  )
}

export function DiffBreak(props: { label: string } | { count: number }) {
  const locale = useContext(DesktopLanguage)
  const label =
    'label' in props
      ? props.label
      : desktopText(locale, 'diff.unmodified_lines', { count: props.count })
  return (
    <div className={styles.separator}>
      <span className={styles.gutter} aria-hidden="true">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
          <circle cx="5" cy="12" r="1.6" />
          <circle cx="12" cy="12" r="1.6" />
          <circle cx="19" cy="12" r="1.6" />
        </svg>
      </span>
      <span className={styles.caption}>{label}</span>
    </div>
  )
}
