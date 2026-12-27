import { createButton } from 'onyxia/pandacss'
import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { hasMessageTable } from './transcript-code-blocks'
import { userMessageLayout } from './user-message-layout'
import styles from './user-message-bubble.style'

const Expand = createButton(() => styles.expand)

type Props = {
  menuEnabled: boolean
  source: string
  expanded: boolean
  onExpand: () => void
  children: ReactNode
}

export function MessageBubble({ user, ...props }: Props & { user: boolean }) {
  if (!user)
    return (
      <div
        className={`transcript-message ${styles.message}`}
        tabIndex={props.menuEnabled ? 0 : undefined}
      >
        {props.children}
      </div>
    )
  return <UserMessageBubble {...props} />
}

function UserMessageBubble({ menuEnabled, source, expanded, onExpand, children }: Props) {
  const table = useMemo(() => hasMessageTable(source), [source])
  const bubble = useRef<HTMLDivElement | null>(null)
  const body = useRef<HTMLDivElement | null>(null)
  const [height, setHeight] = useState(0)
  useLayoutEffect(() => {
    const element = body.current
    if (!element || expanded) return
    const measure = () => setHeight(element.getBoundingClientRect().height)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [expanded])
  const { maxHeight, clipped } = userMessageLayout(height, expanded)
  return (
    <div
      ref={bubble}
      className={styles.bubble}
      tabIndex={menuEnabled ? 0 : -1}
      data-table={table ? 'true' : undefined}
    >
      <div className={styles.viewport} style={{ maxHeight }}>
        <div
          className={styles.body}
          ref={body}
          onFocus={(event) => {
            if (!clipped || !maxHeight || !body.current) return
            const rect = (event.target as HTMLElement | null)?.getBoundingClientRect?.()
            const bottom = body.current.getBoundingClientRect().top + maxHeight
            // The last 18px are obscured by the fade.
            if (rect && rect.bottom > bottom - 18) onExpand()
          }}
        >
          {children}
        </div>
        {clipped && <div className={styles.fade} aria-hidden="true" />}
      </div>
      {clipped && (
        <Expand
          type="button"
          onClick={() => {
            bubble.current?.focus()
            onExpand()
          }}
        >
          Show more
        </Expand>
      )}
    </div>
  )
}
