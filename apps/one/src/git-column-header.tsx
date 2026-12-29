import { useRef } from 'react'
import { columnKey, draggedColumn, minimumColumnWidth } from './git-columns'
import styles from './git-column-header.style'

export function GitColumnHeader({
  label,
  width,
  resize,
}: {
  label: string
  width?: number
  resize(value: number): void
}) {
  const drag = useRef<{ id: number; x: number; width: number } | null>(null)
  if (width === undefined) return <div className={styles.flexible}>{label}</div>
  return (
    <div className={styles.column} style={{ width }}>
      <span className={styles.label}>{label}</span>
      <div
        role="separator"
        tabIndex={0}
        aria-label={label}
        aria-orientation="vertical"
        aria-valuemin={minimumColumnWidth}
        aria-valuenow={width}
        className={styles.handle}
        onPointerDown={(event) => {
          if (event.button !== 0 || drag.current) return
          event.preventDefault()
          event.stopPropagation()
          event.currentTarget.setPointerCapture(event.pointerId)
          drag.current = { id: event.pointerId, x: event.clientX, width }
        }}
        onPointerMove={(event) => {
          const start = drag.current
          if (start?.id === event.pointerId) resize(draggedColumn(start, event.clientX))
        }}
        onPointerUp={(event) => {
          if (event.pointerId === drag.current?.id) drag.current = null
        }}
        onPointerCancel={(event) => {
          if (event.pointerId === drag.current?.id) drag.current = null
        }}
        onLostPointerCapture={(event) => {
          if (event.pointerId === drag.current?.id) drag.current = null
        }}
        onKeyDown={(event) => {
          const next = columnKey(width, event)
          if (next === undefined) return
          event.preventDefault()
          event.stopPropagation()
          resize(next)
        }}
      >
        <div className={styles.bar} />
      </div>
    </div>
  )
}
