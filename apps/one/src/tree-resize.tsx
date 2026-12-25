import { useRef } from 'react'
import { treeResizeKey } from './workspace-tree-width'
import styles from './tree-resize.style'

export function TreeResize({
  label,
  minimum,
  maximum,
  displayedWidth,
  setWidth,
  edge = 'left',
}: {
  label: string
  minimum: number
  maximum: number
  displayedWidth: number
  setWidth: (width: number) => void
  edge?: 'left' | 'right'
}) {
  const drag = useRef<{ pointerId: number; x: number; width: number } | null>(null)
  return (
    <div
      className={edge === 'right' ? `${styles.resize} ${styles.rightEdge}` : styles.resize}
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation="vertical"
      aria-valuemin={minimum}
      aria-valuemax={maximum}
      aria-valuenow={displayedWidth}
      onPointerDown={(event) => {
        if (event.button !== 0 || minimum === maximum) return
        event.preventDefault()
        drag.current = {
          pointerId: event.pointerId,
          x: event.clientX,
          width: displayedWidth,
        }
        event.currentTarget.setPointerCapture(event.pointerId)
      }}
      onPointerMove={(event) => {
        const current = drag.current
        if (current?.pointerId === event.pointerId)
          setWidth(
            Math.max(minimum, Math.min(maximum, current.width + (edge === 'right' ? 1 : -1) * (event.clientX - current.x))),
          )
      }}
      onPointerUp={(event) => {
        if (drag.current?.pointerId === event.pointerId) drag.current = null
      }}
      onPointerCancel={(event) => {
        if (drag.current?.pointerId === event.pointerId) drag.current = null
      }}
      onLostPointerCapture={() => {
        drag.current = null
      }}
      onKeyDown={(event) => {
        const key = edge === 'right'
          ? ({ ArrowLeft: 'ArrowRight', ArrowRight: 'ArrowLeft' }[event.key] ?? event.key)
          : event.key
        const next = treeResizeKey(key, displayedWidth, minimum, maximum)
        if (next === null) return
        event.preventDefault()
        event.stopPropagation()
        if (next !== displayedWidth) setWidth(next)
      }}
    >
      <div className={styles.bar} />
    </div>
  )
}
