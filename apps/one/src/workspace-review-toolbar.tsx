import { SurfaceMenu } from './surface-chooser'
import { useMemo } from 'react'
import { Menu, Tooltip } from 'one/ui'
import {
  sameReviewSource,
  type LastTurnReviewSource,
  type WorkspaceReviewSource,
} from './workspace-review-data'
import { reviewSourceLabel, reviewTotals } from './workspace-review-summary'
import styles from './workspace-review-toolbar.style'

export function ReviewToolbar({
  source,
  latest,
  numstat,
  loading,
  truncated,
  choose,
  refresh,
  close,
}: {
  source: WorkspaceReviewSource
  latest: LastTurnReviewSource | null
  numstat: string
  truncated: boolean
  loading: boolean
  choose: (source: WorkspaceReviewSource) => void
  refresh: () => void
  close: () => void
}) {
  const { additions, deletions } = useMemo(() => reviewTotals(numstat), [numstat])
  const label = reviewSourceLabel(source, latest)
  function option(value: WorkspaceReviewSource | null) {
    const selected = value !== null && sameReviewSource(value, source)
    const name = typeof value === 'string' ? reviewSourceLabel(value, latest) : 'Last Turn'
    return (
      <Menu.Item
        className={styles.item}
        label={name}
        disabled={!value}
        onClick={() => {
          if (value) choose(value)
        }}
      >
        <span className={styles.check}>
          {selected && (
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="m5 12 4 4L19 6" />
            </svg>
          )}
        </span>
        {name}
      </Menu.Item>
    )
  }
  return (
    <div className={styles.toolbar}>
      <Menu.Root>
        <Menu.Trigger aria-label={'Review source, ' + label} className={styles.source}>
          {label}
          <svg
            width="10"
            height="10"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="m6 9 6 6 6-6" />
          </svg>
        </Menu.Trigger>
        <Menu.Popup className={styles.popup}>
          {option(latest)}
          <Menu.Separator className={styles.separator} />
          {option('uncommitted')}
          {option('unstaged')}
          {option('staged')}
          <Menu.Separator className={styles.separator} />
          {option('committed')}
          {option('branch')}
        </Menu.Popup>
      </Menu.Root>
      <span className={styles.added} aria-label={additions + ' additions'}>
        +{additions}
      </span>
      <span className={styles.removed} aria-label={deletions + ' deletions'}>
        -{deletions}
      </span>
      {truncated && (
        <span role="status" className={styles.warning}>
          Large diff · some lines omitted
        </span>
      )}
      <div className={styles.spacer} />
      <Tooltip.Root>
        <Tooltip.Trigger className={styles.action} aria-label="Refresh changes" onClick={refresh}>
          <svg
            className={loading ? styles.spinning : undefined}
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path
              d={loading ? 'M21 12a9 9 0 1 1-6.22-8.56' : 'M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5'}
              transform={loading ? undefined : 'translate(24 0) scale(-1 1)'}
            />
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup side="bottom" className={styles.tip}>
          Refresh changes
        </Tooltip.Popup>
      </Tooltip.Root>
      <SurfaceMenu />
      <Tooltip.Root>
        <Tooltip.Trigger className={styles.action} aria-label="Close review" onClick={close}>
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="M6 6l12 12M18 6 6 18" />
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup side="bottom" className={styles.tip}>
          Close review
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
  )
}
