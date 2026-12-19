import { useRef } from 'react'
import { treeResizeKey } from './workspace-tree-width'
import styles from './tree-resize.style'

export function TreeResize({
  label,
  minimum,
  maximum,
  displayedWidth,
  setWidth,
}: {
  label: string
  minimum: number
  maximum: number
  displayedWidth: number
  setWidth: (width: number) => void
}) {
  const drag = useRef<{ pointerId: number; x: number; width: number } | null>(null)
  return (
    <div
      className={styles.resize}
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
            Math.max(minimum, Math.min(maximum, current.width - (event.clientX - current.x))),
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
        const next = treeResizeKey(event.key, displayedWidth, minimum, maximum)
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
