import { useContext } from 'react'
import { Tooltip } from 'one/ui'
import { TransferProgress } from './friend-message-provider'
import styles from './transfer-indicator.style'
import transcript from './transcript-view.style'

export function TransferIndicator({ open }: { open(): void }) {
  const progress = useContext(TransferProgress)
  if (!progress) return null
  const label = progress.count + ' transfer(s) in progress — open Friends'
  const { fraction } = progress
  return (
    <Tooltip.Root>
      <Tooltip.Trigger className={styles.button} aria-label={label} onClick={open}>
        <svg
          width="13"
          height="13"
          viewBox="0 0 16 16"
          fill="none"
          strokeWidth="2"
          aria-hidden="true"
          className={fraction === null ? styles.spin : undefined}
        >
          {fraction !== null && <circle cx="8" cy="8" r="6" stroke="var(--hairline)" />}
          <circle
            cx="8"
            cy="8"
            r="6"
            stroke="currentColor"
            strokeDasharray={String((fraction ?? 0.75) * 12 * Math.PI) + ' 38'}
            transform="rotate(-90 8 8)"
          />
        </svg>
      </Tooltip.Trigger>
      <Tooltip.Popup className={transcript.tooltip} side="top">
        {label}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}
