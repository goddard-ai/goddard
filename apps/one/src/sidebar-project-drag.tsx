import { Tooltip } from 'one/ui'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { DesktopLanguage, desktopText } from './desktop-language'
import { sidebarDisclosureKey } from './sidebar-history'
import { PickerIcon } from './picker-icon'
import styles from './sidebar-project-drag.style'

export function createProjectDrag() {
  return proxy<{ target: string | null }>({ target: null })
}

function targetAt(x: number, y: number) {
  return (
    document
      .elementFromPoint(x, y)
      ?.closest('[data-sidebar-project]')
      ?.getAttribute('data-sidebar-project') ?? null
  )
}

export function ManualProjectToggle({
  drag,
  id,
  label,
  expanded,
  className,
  children,
  toggle,
  move,
}: {
  drag: ReturnType<typeof createProjectDrag>
  id: string
  label: string
  expanded: boolean
  className: string
  children: ReactNode
  toggle: () => void
  move: (destination: -1 | 1 | string) => void
}) {
  const hint = desktopText(useContext(DesktopLanguage), 'sidebar.project_reorder_hint')
  const pointer = useRef<{ id: number; x: number; y: number; moving: boolean } | null>(null)
  const suppressClick = useRef(false)
  const [preview, setPreview] = useState<{ left: number; top: number } | null>(null)
  const hovered = useSnapshot(drag).target === id
  function cancel() {
    if (!pointer.current) return
    pointer.current = null
    drag.target = null
    setPreview(null)
  }
  useEffect(
    () => () => {
      if (pointer.current) drag.target = null
    },
    [drag],
  )
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={`${className} ${styles.target}`}
        aria-expanded={expanded}
        aria-label={label}
        data-drop={hovered}
        onPointerDown={(event) => {
          if (event.button !== 0 || pointer.current) return
          suppressClick.current = false
          event.currentTarget.setPointerCapture(event.pointerId)
          pointer.current = {
            id: event.pointerId,
            x: event.clientX,
            y: event.clientY,
            moving: false,
          }
        }}
        onPointerMove={(event) => {
          const press = pointer.current
          if (!press || press.id !== event.pointerId) return
          if (!(event.buttons & 1)) return cancel()
          if (!press.moving) {
            if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < 5) return
            press.moving = true
            suppressClick.current = true
            event.currentTarget.focus()
          }
          drag.target = targetAt(event.clientX, event.clientY)
          setPreview({ left: event.clientX + 6, top: event.clientY + 6 })
        }}
        onPointerUp={(event) => {
          const press = pointer.current
          if (!press || press.id !== event.pointerId) return
          cancel()
          if (!press.moving) return
          const target = targetAt(event.clientX, event.clientY)
          if (target) move(target)
        }}
        onPointerCancel={(event) => {
          if (pointer.current?.id === event.pointerId) cancel()
        }}
        onLostPointerCapture={(event) => {
          if (pointer.current?.id === event.pointerId) cancel()
        }}
        onKeyDown={(event) => {
          if (event.key === 'Escape' && pointer.current) {
            event.preventDefault()
            event.stopPropagation()
            cancel()
            return
          }
          if (sidebarDisclosureKey(event.key, expanded)) {
            event.preventDefault()
            event.stopPropagation()
            cancel()
            toggle()
            return
          }
          if (!event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return
          if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return
          event.preventDefault()
          event.stopPropagation()
          cancel()
          move(event.key === 'ArrowUp' ? -1 : 1)
        }}
        onClick={(event) => {
          if (!suppressClick.current || event.detail === 0) toggle()
          suppressClick.current = false
        }}
      >
        {children}
      </Tooltip.Trigger>
      {!preview && <Tooltip.Popup className={styles.hint}>{hint}</Tooltip.Popup>}
      {preview &&
        document.body &&
        createPortal(
          <div aria-hidden="true" className={styles.preview} style={preview}>
            <span className={styles.folder}>
              <PickerIcon icon="folder" size={11} />
            </span>
            {label}
          </div>,
          document.body,
        )}
    </Tooltip.Root>
  )
}
