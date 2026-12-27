import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { taskPanelElement } from './task-panel'

// A remote ownership check and a pending checkout operation can each replace
// the focused loading panel. Carry focus only through the same task's swap.
export function useTaskPanelHandoff(scope: string | null, waiting: boolean) {
  const focused = useRef<string | null>(null)
  useLayoutEffect(() => {
    const restore = focused.current === scope && scope !== null && !waiting
    focused.current = null
    if (restore && (!document.activeElement || document.activeElement === document.body))
      taskPanelElement()?.focus()
  }, [scope, waiting])
  return focused
}

export function WaitingTaskPanel({
  focus,
  scope,
  children,
}: {
  focus: { current: string | null }
  scope: string
  children: ReactNode
}) {
  // Capture before React detaches the old aside and clears activeElement.
  useLayoutEffect(() => () => {
    focus.current = taskPanelElement()?.contains(document.activeElement) ? scope : null
  }, [focus, scope])
  return <>{children}</>
}
