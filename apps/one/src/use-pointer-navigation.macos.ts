import { Bundle, NotificationCenter, ProcessInfo } from 'one/macos/Foundation'
import { useEffect, useRef } from 'react'
import { isPackagedPreview } from './desktop-directory.macos'
import { trackpadNavigation } from './trackpad-navigation'

export function usePointerNavigation(
  trackpad: boolean,
  move: (direction: -1 | 1) => void,
  report: (message: string) => void,
) {
  const latest = useRef({ move, report })
  latest.current = { move, report }
  useEffect(() => {
    let active = true
    const cleanup: Array<() => void> = []
    function stop() {
      active = false
      for (const remove of cleanup) remove()
    }
    try {
      const path = isPackagedPreview()
        ? Bundle.main.builtInPlugInsPath + '/Trackpad.bundle'
        : ProcessInfo.processInfo.environment.GODDARD_ONE_TRACKPAD
      const plugin = path && Bundle.initPath(path)
      if (!plugin) throw new Error()
      if (!plugin.isLoaded) plugin.loadAndReturnError()
      const center = NotificationCenter.default
      function listen(name: string, callback: (object: unknown) => void) {
        const observer = center.addObserver(name, null, null, (note) => {
          if (active) callback(note.object)
        })
        cleanup.push(() => center.removeObserver(observer))
      }
      listen('GoddardNavigateBack', () => latest.current.move(-1))
      listen('GoddardNavigateForward', () => latest.current.move(1))
      center.postNameObject('GoddardMouseStart')
      cleanup.push(() => center.postNameObject('GoddardMouseStop'))
      if (trackpad) {
        const sample = trackpadNavigation((direction) => latest.current.move(direction))
        listen('GoddardTrackpadSample', (values) => {
          if (Array.isArray(values) && values.length === 7)
            sample(values[0], values[1], values[2], values[3], values[4], values[5], values[6])
        })
        center.postNameObject('GoddardTrackpadStart')
        cleanup.push(() => center.postNameObject('GoddardTrackpadStop'))
      }
      return stop
    } catch {
      stop()
      latest.current.report('Mouse and trackpad history navigation could not start.')
    }
  }, [trackpad])
}
