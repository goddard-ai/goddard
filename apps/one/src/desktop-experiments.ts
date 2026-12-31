import type { DaemonSettings, WakuClient } from '@waku/client'
import { useSyncExternalStore } from 'react'

const disabled = { boss: false, wireframes: false, computerUse: false, integrations: false }
const stores = new WeakMap<WakuClient, ReturnType<typeof createExperimentStore>>()

// The desktop and plan previews share one settings stream. The last subscriber
// drops both the listeners and the opt-ins, so a later mount must confirm them.
function createExperimentStore(desktop: WakuClient) {
  let snapshot = disabled
  const listeners = new Set<() => void>()
  let stop: (() => void) | undefined

  function publish(settings?: DaemonSettings) {
    const boss = settings?.boss_experiment_enabled === true
    const wireframes = settings?.wireframes_experiment_enabled === true
    const computerUse = settings?.computer_use_experiment_enabled === true
    const integrations = settings?.integrations_enabled === true
    if (snapshot.boss === boss && snapshot.integrations === integrations &&
        snapshot.wireframes === wireframes && snapshot.computerUse === computerUse) return
    snapshot = { boss, wireframes, computerUse, integrations }
    for (const listener of listeners) listener()
  }

  function start() {
    let online = false
    let generation = 0
    const settings = desktop.subscribeSettings(value => {
      if (!online) return
      generation++
      publish(value)
    })
    const connection = desktop.subscribeConnectionState(status => {
      online = status === 'connected'
      const request = ++generation
      if (!online) return publish()
      void desktop.request({ type: 'getSettings' }).then(
        result => {
          if (request === generation) publish(result.type === 'settings' ? result.settings : undefined)
        },
        () => {
          if (request === generation) publish()
        },
      )
    })
    return () => {
      online = false
      generation++
      settings()
      connection()
      snapshot = disabled
    }
  }

  return {
    getSnapshot: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener)
      stop ??= start()
      return () => {
        listeners.delete(listener)
        if (listeners.size) return
        stop?.()
        stop = undefined
      }
    },
  }
}

export function desktopExperiments(desktop: WakuClient) {
  let store = stores.get(desktop)
  if (!store) {
    store = createExperimentStore(desktop)
    stores.set(desktop, store)
  }
  return store
}

const offline = { getSnapshot: () => disabled, subscribe: () => () => {} }

export function useDesktopExperiments(desktop: WakuClient | null) {
  const store = desktop ? desktopExperiments(desktop) : offline
  return useSyncExternalStore(store.subscribe, store.getSnapshot)
}
