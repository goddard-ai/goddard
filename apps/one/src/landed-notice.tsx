import type { TranscriptNotice, WakuClient } from '@waku/client'
import { LandedPush } from './landed-push'
import styles from './landed-notice.style'

export function LandedNotice({
  notice,
  client,
  cwd,
  current,
  checkout,
  expanded,
  showAll,
  onExpandedChange,
  onShowAllChange,
}: {
  notice: Extract<TranscriptNotice, { type: 'landed' }>
  client: WakuClient | null
  cwd: string | null
  current?: () => boolean
  checkout?: string
  expanded: boolean
  showAll: boolean
  onExpandedChange: (value: boolean) => void
  onShowAllChange: (value: boolean) => void
}) {
  const commits = showAll ? notice.commits : notice.commits.slice(0, 5)
  const unloaded = Math.max(0, notice.ahead - notice.commits.length)
  return (
    <div className={styles.card}>
      <button
        type="button"
        className={styles.header}
        aria-expanded={expanded}
        onClick={() => onExpandedChange(!expanded)}
      >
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
          <circle cx="18" cy="18" r="3" />
          <circle cx="6" cy="6" r="3" />
          <path d="M6 21V9a9 9 0 0 0 9 9" />
        </svg>
        <span>Landed on {notice.base}</span>
      </button>
      {expanded && (
        <div className={styles.body}>
          {client && cwd && (
            <LandedPush
              client={client}
              cwd={cwd}
              base={notice.base}
              current={current}
              checkout={checkout}
            />
          )}
          {commits.map((commit) => (
            <div className={styles.commit} key={commit.sha}>
              <span className={styles.hash}>{commit.short_sha}</span>
              <span>{commit.subject}</span>
            </div>
          ))}
          {!showAll && notice.commits.length > 5 && (
            <button type="button" onClick={() => onShowAllChange(true)}>
              Show {notice.commits.length - 5} more
            </button>
          )}
          {showAll && notice.commits.length > 5 && (
            <button type="button" onClick={() => onShowAllChange(false)}>
              Show less
            </button>
          )}
          {unloaded > 0 && (
            <p>
              {unloaded} more {unloaded === 1 ? 'commit' : 'commits'}
            </p>
          )}
        </div>
      )}
    </div>
  )
}
