import { MarkerIcon, type useTurnMarker } from './status-markers'
import markerStyles from './status-markers.style'
import type { SessionStatus } from '@waku/client'
import styles from './task-status.style'

export function taskStatusLabel(
  status: SessionStatus,
  unread: boolean,
  landed = false,
  landConflict = false,
): string {
  if (status === 'connecting') return 'Connecting'
  if (status === 'working') return 'Working'
  if (status === 'waiting') return 'Waiting for input'
  if (status === 'background') return 'Working in background'
  if (status === 'failed') return 'Failed'
  return landConflict
    ? 'Landing stopped on rebase conflicts'
    : unread
      ? 'Unread reply'
      : landed
        ? 'Landed'
        : ''
}

export function TaskStatus({
  status,
  marker,
  unread,
  landed = false,
  landConflict = false,
}: {
  status: SessionStatus
  marker?: ReturnType<typeof useTurnMarker>
  unread: boolean
  landed?: boolean
  landConflict?: boolean
}) {
  const common = {
    width: 12,
    height: 12,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    strokeWidth: 2,
    strokeLinecap: 'round' as const,
    strokeLinejoin: 'round' as const,
    'aria-hidden': true as const,
  }
  return (
    <span className={styles.slot} aria-hidden="true">
      {(status === 'working' || status === 'connecting') && (
        <svg {...common} className={styles.spinning}>
          <path d="M21 12a9 9 0 1 1-6.219-8.56" />
        </svg>
      )}
      {status === 'waiting' && (
        <svg {...common} className={styles.waiting}>
          <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 20h16a2 2 0 0 0 1.73-2Z" />
          <path d="M12 9v4" />
          <path d="M12 17h.01" />
        </svg>
      )}
      {status === 'background' && (
        <svg {...common}>
          <path d="M5 22h14M5 2h14M17 22v-4.172a2 2 0 0 0-.586-1.414L12 12l-4.414 4.414A2 2 0 0 0 7 17.828V22M7 2v4.172a2 2 0 0 0 .586 1.414L12 12l4.414-4.414A2 2 0 0 0 17 6.172V2" />
        </svg>
      )}
      {status === 'failed' && (
        <svg {...common} className={styles.failed}>
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      )}
      {status === 'idle' && marker && !unread && !landed && !landConflict && (
        <span className={markerStyles.marker} data-tone={marker.tone}>
          <MarkerIcon icon={marker.icon} size={12} />
        </span>
      )}
      {status === 'idle' && unread && !landConflict && <span className={styles.unread} />}
      {status === 'idle' && (landConflict || (!unread && landed)) && (
        <svg {...common} className={styles.landed}>
          <path d="M20 6 9 17l-5-5" />
        </svg>
      )}
    </span>
  )
}
