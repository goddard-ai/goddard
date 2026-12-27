import { Tooltip } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import styles from './task-toast.style'

export function TaskToast({
  message,
  onDismiss,
  onUndo,
  action,
  onOpen,
  error,
  pending,
  persistent,
}: {
  message: string
  onDismiss?: () => void
  onOpen?: () => void
  onUndo?: () => void
  action?: { label: string; run: () => void }
  error?: boolean
  pending?: boolean
  persistent?: boolean
}) {
  const remaining = useRef(5000)
  const dismiss = useRef(onDismiss)
  dismiss.current = onDismiss
  const [hovered, setHovered] = useState(false)
  const [focused, setFocused] = useState(false)
  useEffect(() => {
    if (hovered || focused || pending || persistent) return
    const start = Date.now()
    const timer = setTimeout(() => dismiss.current?.(), remaining.current)
    return () => {
      clearTimeout(timer)
      remaining.current -= Date.now() - start
    }
  }, [hovered, focused, pending, persistent])
  return (
    <div className={styles.layer}>
      <div
        className={styles.toast}
        onPointerEnter={() => setHovered(true)}
        onPointerLeave={() => setHovered(false)}
      >
        {!pending && (
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            className={error ? styles.error : styles.check}
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d={error ? 'M18 6 6 18M6 6l12 12' : 'M20 6 9 17l-5-5'} />
          </svg>
        )}
        <span role="status">{message}</span>
        {onOpen && (
          <Tooltip.Root>
            <Tooltip.Trigger
              className={styles.undo}
              onFocus={() => setFocused(true)}
              onBlur={() => setFocused(false)}
              onClick={onOpen}
            >
              Open ⌘⌥O
            </Tooltip.Trigger>
            <Tooltip.Popup side="bottom" sideOffset={6} className={styles.tooltip}>
              ⌘⌥⇧O opens it in a browser tab
            </Tooltip.Popup>
          </Tooltip.Root>
        )}
        {(action || onUndo) && (
          <button
            type="button"
            className={styles.undo}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
            onClick={action?.run ?? onUndo}
          >
            {action?.label ?? 'Undo'}
          </button>
        )}
        {onDismiss && (
          <button
            type="button"
            aria-label="Dismiss notification"
            className={styles.dismiss}
            onClick={onDismiss}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
          >
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              aria-hidden="true"
            >
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        )}
      </div>
    </div>
  )
}
