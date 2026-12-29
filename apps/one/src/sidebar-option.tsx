import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from 'react'
import { createSidebarOptionPeek } from './sidebar-option-state'
import styles from './sidebar-option.style'

type Group = { id: string; scope?: object | null }
type Engagement = Group & { sticky: boolean }
const SidebarOption = createContext<{
  held: boolean
  engaged: Engagement | null
  toggle: (group: Group, sticky: boolean) => void
  release: (group: Group, force: boolean) => void
}>({ held: false, engaged: null, toggle: () => {}, release: () => {} })
const SidebarGroup = createContext<Group | null>(null)
const matches = (left: Group | null, right: Group | null) =>
  !!left && !!right && left.id === right.id && left.scope === right.scope

export function useSidebarOption() {
  const { held, engaged } = useContext(SidebarOption)
  const group = useContext(SidebarGroup)
  return held || matches(engaged, group)
}

export function SidebarOptionProvider({ children }: { children: ReactNode }) {
  const [held, setHeld] = useState(false)
  const [engaged, setEngaged] = useState<Engagement | null>(null)
  const toggle = useCallback((group: Group, sticky: boolean) => {
    setEngaged((current) => (matches(current, group) ? null : { ...group, sticky }))
  }, [])
  const release = useCallback((group: Group, force: boolean) => {
    setEngaged((current) =>
      matches(current, group) && (force || !current?.sticky) ? null : current,
    )
  }, [])
  useEffect(() => {
    const peek = createSidebarOptionPeek(setHeld)
    function key(raw: Event) {
      const event = raw as unknown as KeyboardEvent
      peek.update(event.altKey)
    }
    document.addEventListener('keydown', key, true)
    document.addEventListener('keyup', key, true)
    const blur = () => {
      peek.clear()
      setEngaged(null)
    }
    window.addEventListener('blur', blur)
    return () => {
      document.removeEventListener('keydown', key, true)
      document.removeEventListener('keyup', key, true)
      window.removeEventListener('blur', blur)
      peek.dispose()
    }
  }, [])
  return (
    <SidebarOption.Provider value={{ held, engaged, toggle, release }}>
      {children}
    </SidebarOption.Provider>
  )
}

export function SidebarOptionGroup({ id, scope, children }: Group & { children: ReactNode }) {
  const { release } = useContext(SidebarOption)
  useEffect(() => () => release({ id, scope }, true), [id, scope, release])
  return (
    <SidebarGroup.Provider value={{ id, scope }}>
      <section className="project-group" onPointerLeave={() => release({ id, scope }, false)}>
        {children}
      </section>
    </SidebarGroup.Provider>
  )
}

export function SidebarGroupHeading({
  children,
  className,
}: {
  children: ReactNode
  className?: string
}) {
  const group = useContext(SidebarGroup)
  const { engaged, toggle, release } = useContext(SidebarOption)
  const [hovered, setHovered] = useState(false)
  const active = matches(engaged, group)
  return (
    <div
      data-sidebar-project={group?.id === 'projectless' ? 'chats' :
        group?.id.startsWith('project:') ? group.id.slice('project:'.length) : undefined}
      className={`${styles.heading} ${className ?? ''}`}
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
    >
      {children}
      {group && (
        <span className={styles.slot}>
          <button
            type="button"
            className={`${styles.eye} ${hovered || active ? styles.eyeVisible : ''} ${active ? styles.eyeActive : styles.eyeInactive}`}
            aria-label="Hold Option for this group"
            aria-pressed={active}
            onClick={(event) => {
              event.stopPropagation()
              toggle(group, event.detail === 0)
            }}
            onKeyDown={(event) => {
              if (event.key === 'Escape' && active) {
                event.stopPropagation()
                release(group, true)
              }
            }}
          >
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
              <circle cx="12" cy="12" r="3" />
            </svg>
          </button>
        </span>
      )}
    </div>
  )
}
