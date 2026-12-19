import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { createSidebarOptionPeek } from './sidebar-option-state'

const SidebarOption = createContext(false)
export const useSidebarOption = () => useContext(SidebarOption)

export function SidebarOptionProvider({ children }: { children: ReactNode }) {
  const [held, setHeld] = useState(false)
  useEffect(() => {
    const peek = createSidebarOptionPeek(setHeld)
    function key(raw: Event) {
      const event = raw as unknown as KeyboardEvent
      peek.update(event.altKey)
    }
    document.addEventListener('keydown', key, true)
    document.addEventListener('keyup', key, true)
    window.addEventListener('blur', peek.clear)
    return () => {
      document.removeEventListener('keydown', key, true)
      document.removeEventListener('keyup', key, true)
      window.removeEventListener('blur', peek.clear)
      peek.dispose()
    }
  }, [])
  return <SidebarOption.Provider value={held}>{children}</SidebarOption.Provider>
}
