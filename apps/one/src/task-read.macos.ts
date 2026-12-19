import { NSApplication } from 'one/macos/AppKit'
import type { AgentSession } from '@waku/client'
import type { createUnseenReplies } from './unseen-replies'

export function watchTaskRead(
  unseen$: ReturnType<typeof createUnseenReplies>,
  selectedTask: AgentSession,
  delay: number,
  current: () => boolean = () => true,
) {
  let timer: ReturnType<typeof setTimeout> | undefined
  let active = false
  let focusGeneration = 0
  let disposed = false
  const updateVisit = (event?: Event) => {
    if (event?.type === 'focus') {
      focusGeneration++
      active = true
    } else if (event?.type === 'blur') {
      focusGeneration++
      active = false
    }
    if (timer !== undefined) clearTimeout(timer)
    timer = undefined
    if (!active || document.visibilityState !== 'visible') return
    const manualVersion = unseen$.manualVersions[selectedTask.id] ?? 0
    timer = setTimeout(
      () => {
        if (
          active &&
          current() &&
          document.visibilityState === 'visible' &&
          (unseen$.manualVersions[selectedTask.id] ?? 0) === manualVersion
        )
          unseen$.markSeen(selectedTask)
      },
      Math.min(delay * 1000, 2_147_483_647),
    )
  }
  updateVisit()
  document.addEventListener('visibilitychange', updateVisit)
  window.addEventListener('focus', updateVisit)
  window.addEventListener('blur', updateVisit)
  const request = focusGeneration
  void NSApplication.shared
    .then((application) => application.isActive)
    .then((isActive) => {
      if (disposed || request !== focusGeneration) return
      active = isActive
      updateVisit()
    })
    .catch(() => {})
  return () => {
    disposed = true
    if (timer !== undefined) clearTimeout(timer)
    document.removeEventListener('visibilitychange', updateVisit)
    window.removeEventListener('focus', updateVisit)
    window.removeEventListener('blur', updateVisit)
  }
}
