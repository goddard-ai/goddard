import type { UpstreamStatus } from '@waku/client'
import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import styles from './branch-counts.style'

export function BranchCounts({ upstream, picker }: { upstream: UpstreamStatus; picker?: boolean }) {
  const locale = useContext(DesktopLanguage)
  return (
    <>
      {(['behind', 'ahead'] as const).map((direction) => {
        const count = upstream[direction]
        if (!count) return null
        const key =
          direction === 'behind'
            ? count === 1
              ? 'sync.behind_one'
              : 'sync.behind_many'
            : count === 1
              ? 'sync.ahead_one'
              : 'sync.ahead_many'
        return (
          <span
            key={direction}
            className={picker ? styles.picker : styles.history}
            aria-label={desktopText(locale, key, { count, upstream: upstream.name })}
          >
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
              <path
                d={direction === 'behind' ? 'M12 5v14m-7-7 7 7 7-7' : 'M12 19V5m-7 7 7-7 7 7'}
              />
            </svg>
            {count}
          </span>
        )
      })}
    </>
  )
}
