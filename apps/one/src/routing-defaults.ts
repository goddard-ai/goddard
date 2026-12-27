import {
  readComposerPreferences,
  rememberComposerSession,
  writeComposerPreferences,
  type AgentSession,
} from '@waku/client'

type StorageLike = Pick<Storage, 'getItem' | 'setItem'> | null
export type RoutingMode = 'disabled' | 'show_in_model_picker' | 'default_model'

export function routingMode(settings: unknown): RoutingMode {
  const value = settings as { auto_model_routing?: unknown; model_router_enabled?: unknown }
  switch (value?.auto_model_routing) {
    case 'disabled':
    case 'default_model':
    case 'show_in_model_picker':
      return value.auto_model_routing
    default:
      return value?.model_router_enabled === false ? 'disabled' : 'show_in_model_picker'
  }
}

// Like desktop app state, the Auto pick belongs to the desktop profile.
// Concrete provider/model preferences stay with the daemon that runs them.
export function routingDefaults(profile: string) {
  const key = 'one.lastAutoRoute.' + profile
  let last: boolean | undefined
  return {
    restore(storage: StorageLike, legacy?: unknown) {
      if (last !== undefined) return
      try {
        const saved = storage?.getItem(key)
        if (saved === 'true' || saved === 'false') last = saved === 'true'
      } catch {
        // In-memory picks and the imported state still work.
      }
      if (last === undefined && legacy && typeof legacy === 'object' && 'last_auto_route' in legacy)
        last = legacy.last_auto_route === true
    },
    pending(mode: RoutingMode) {
      return mode === 'default_model' || (mode === 'show_in_model_picker' && last === true)
    },
    remember(storage: StorageLike, owner: string, task: AgentSession) {
      if (task.incognito) return
      last = !!(task.auto_route || task.route_decision)
      try {
        storage?.setItem(key, String(last))
      } catch {
        // A failed preference write must not turn a successful send into a retry.
      }
      const previous = readComposerPreferences(storage, owner)
      const next = task.model
        ? rememberComposerSession(previous, task)
        : {
            ...previous,
            lastProvider: task.provider,
            lastModel: null,
            lastReasoningEffort: null,
            lastServiceTier: null,
            lastContextWindow: null,
          }
      writeComposerPreferences(storage, owner, next)
    },
  }
}
