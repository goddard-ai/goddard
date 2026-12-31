import { Bundle, NotificationCenter, ProcessInfo } from 'one/macos/Foundation'
import { useEffect, useRef } from 'react'
import { isPackagedPreview } from './desktop-directory.macos'
import { trackpadNavigation } from './trackpad-navigation'

export function useTrackpadNavigation(
  enabled: boolean,
  move: (direction: -1 | 1) => void,
  report: (message: string) => void,
) {
  const latest = useRef({ move, report })
  latest.current = { move, report }
  useEffect(() => {
    if (!enabled) return
    try {
      const path = isPackagedPreview()
        ? Bundle.main.builtInPlugInsPath + '/Trackpad.bundle'
        : ProcessInfo.processInfo.environment.GODDARD_ONE_TRACKPAD
      const plugin = path && Bundle.initPath(path)
      if (!plugin) throw new Error()
      if (!plugin.isLoaded) plugin.loadAndReturnError()
      const sample = trackpadNavigation((direction) => latest.current.move(direction))
      const center = NotificationCenter.default
      let active = true
      const observer = center.addObserver('GoddardTrackpadSample', null, null, (note) => {
        if (!active) return
        const values = note.object
        if (Array.isArray(values) && values.length === 7)
          sample(values[0], values[1], values[2], values[3], values[4], values[5], values[6])
      })
      center.postNameObject('GoddardTrackpadStart')
      return () => {
        active = false
        center.removeObserver(observer)
        center.postNameObject('GoddardTrackpadStop')
      }
    } catch {
      latest.current.report('Three-finger swipe navigation could not start.')
    }
  }, [enabled])
}
