import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { createSidebarShortcutHold, sidebarShortcutLabel } from './sidebar-shortcut-hold'
import styles from './sidebar-shortcut-tags.style'

const Targets = createContext<readonly string[] | null>(null)

export function SidebarShortcutTags({
  enabled,
  targets,
  children,
}: {
  enabled: boolean
  targets(): readonly string[]
  children: ReactNode
}) {
  const [visible, setVisible] = useState(false)
  useEffect(() => {
    if (!enabled) return
    const hold = createSidebarShortcutHold(setVisible)
    const down = (event: Event) => hold.update(event as KeyboardEvent, true)
    const up = (event: Event) => hold.update(event as KeyboardEvent, false)
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', hold.clear)
    return () => {
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', hold.clear)
      hold.clear()
    }
  }, [enabled])
  return (
    <Targets.Provider value={enabled && visible ? targets().slice(0, 9) : null}>{children}</Targets.Provider>
  )
}

export function SidebarShortcutTag({ id, planning }: { id: string; planning?: boolean }) {
  const ids = useContext(Targets)
  const label = ids && sidebarShortcutLabel(ids, id)
  if (!label) return null
  if (planning) return <span className={styles.planning}>{label}</span>
  return (
    <span className={styles.overlay}>
      <span className={styles.fade} />
      <span className={styles.end}>
        <span className={styles.tag}>{label}</span>
      </span>
    </span>
  )
}
