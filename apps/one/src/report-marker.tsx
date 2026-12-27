import { Tooltip } from 'one/ui'
import transcript from './transcript-view.style'
import { createButton } from 'onyxia/pandacss'
import { useContext, useRef } from 'react'
import type { ReportTrigger } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { reportLabel, reportSummary, type ReportRow } from './transcript-reports'
import styles from './report-marker.style'

const Row = createButton(() => styles.row)
const paths = {
  right: 'm9 18 6-6-6-6',
  down: 'm6 9 6 6 6-6',
  failed: 'M7.86 2h8.28L22 7.86v8.28L16.14 22H7.86L2 16.14V7.86ZM9 9l6 6m0-6-6 6',
  warning: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 8v4m0 4h.01',
  finished: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0Zm-14 0 3 3 5-6',
  plan: 'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8ZM14 2v6h6M8 13h8M8 17h8M8 9h2',
}

function Icon({ name, size = 12 }: { name: keyof typeof paths; size?: number }) {
  const color = name === 'failed' ? 'danger' : name === 'warning' ? 'warning' : 'text-tertiary'
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      stroke={`var(--${color})`}
      fill="none"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={paths[name]} />
    </svg>
  )
}

function status(reports: ReportTrigger[]) {
  if (reports.some((r) => r.kind === 'failed')) return 'failed'
  if (
    reports.some(
      (r) => r.kind === 'blocker' || r.kind === 'finishedWithBlocker' || r.kind === 'interrupted',
    )
  )
    return 'warning'
  return reports.length === 1 && reports[0]?.kind === 'planFinalized' ? 'plan' : 'finished'
}

export function ReportMarker({
  row,
  open,
  toggle,
  available,
  visit,
  first,
}: {
  row: ReportRow
  open: boolean
  toggle: () => void
  available: ReadonlySet<string>
  visit?: (url: string) => void
  first: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const header = useRef<HTMLButtonElement>(null)
  const { reports } = row
  const during = reports[0]?.boundary === 'steer'
  function entry(report: ReportTrigger) {
    const label = reportLabel(locale, report, during)
    const title = report.jobTitle ? ' · ' + report.jobTitle : ''
    const enabled = !!visit && available.has(report.employee)
    const tooltip = enabled
      ? label + title
      : desktopText(
          locale,
          report.kind === 'planFinalized'
            ? 'boss.trigger_plan_unavailable'
            : 'boss.trigger_unavailable',
        )
    return (
      <Tooltip.Root key={report.eventId}>
        <Tooltip.Trigger
          render={
            enabled ? (
              <Row type="button" onClick={() => visit?.('goddard://task/' + report.employee)} />
            ) : (
              <div className={styles.row} aria-disabled="true" />
            )
          }
        >
          <Icon name={status([report])} />
          <span className={styles.label}>
            {label}
            <span className={styles.title}>{title}</span>
          </span>
        </Tooltip.Trigger>
        <Tooltip.Popup className={transcript.tooltip} side="top">
          {tooltip}
        </Tooltip.Popup>
      </Tooltip.Root>
    )
  }
  const summary = reports.length > 1 ? reportSummary(locale, reports) : ''
  return (
    <div className={styles.marker} data-opening={!during} data-first={first}>
      {reports.length === 1 ? (
        entry(reports[0]!)
      ) : (
        <>
          <Tooltip.Root>
            <Tooltip.Trigger
              render={<Row type="button" ref={header} aria-expanded={open} onClick={toggle} />}
            >
              <Icon name={open ? 'down' : 'right'} size={11.5} />
              <Icon name={status(reports)} />
              <span className={styles.label}>{summary}</span>
            </Tooltip.Trigger>
            <Tooltip.Popup className={transcript.tooltip} side="top">
              {summary}
            </Tooltip.Popup>
          </Tooltip.Root>
          {open && (
            <div
              className={styles.entries}
              onKeyDown={(event) => {
                if (event.key !== 'Escape') return
                event.stopPropagation()
                event.preventDefault()
                toggle()
                header.current?.focus()
              }}
            >
              {reports.map(entry)}
            </div>
          )}
        </>
      )}
    </div>
  )
}
