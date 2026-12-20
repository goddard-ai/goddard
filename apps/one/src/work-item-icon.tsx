import type { ComposerWorkItem } from './composer-work-items'
import styles from './work-item-icon.style'

// These are the same icon paths as the existing desktop's GitHub badges.
export function WorkItemIcon({ item, size = 12 }: { item: ComposerWorkItem; size?: number }) {
  const color =
    item.state === 'open'
      ? styles.open
      : item.state === 'merged' || (item.kind === 'issue' && item.state === 'closed')
        ? styles.done
        : item.state === 'closed'
          ? styles.closed
          : styles.muted
  return (
    <svg
      className={`${styles.icon} ${color}`}
      style={{ width: size, height: size }}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {item.kind === 'issue' ? (
        <>
          <circle cx="12" cy="12" r="10" />
          {item.state === 'open' ? (
            <circle cx="12" cy="12" r="1" />
          ) : item.state === 'notPlanned' ? (
            <path d="M4.929 4.929 19.07 19.071" />
          ) : (
            <path d="m16 9-5.5 5.5L8 12" />
          )}
        </>
      ) : (
        <>
          <circle cx="18" cy="18" r="3" />
          <circle cx="6" cy="6" r="3" />
          {item.state === 'merged' ? (
            <path d="M6 21V9a9 9 0 0 0 9 9" />
          ) : (
            <>
              <path d="M6 9v12" />
              {item.state === 'draft' ? (
                <>
                  <path d="M18 6V5" />
                  <path d="M18 11v-1" />
                </>
              ) : item.state === 'closed' ? (
                <>
                  <path d="m15.5 3.5 5 5" />
                  <path d="m15.5 8.5 5-5" />
                  <path d="M18 11.62V15" />
                </>
              ) : (
                <path d="M13 6h3a2 2 0 0 1 2 2v7" />
              )}
            </>
          )}
        </>
      )}
    </svg>
  )
}
