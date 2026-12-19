import type { WakuClient } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import type { ManagedDaemonSettings } from './managed-daemon'

export type ListenerSettings = { enabled: boolean; port: number; allowedOrigins: string[] }
type Storage = {
  read(): string | null
  write(text: string): void
  credentials?: {
    get(id: string): Promise<string | null>
    set(id: string, value: string): Promise<void>
    remove(id: string): Promise<void>
  }
}

export function listenerFields(portText: string, originsText: string): ListenerSettings {
  const port = Number(portText)
  if (!/^\d+$/.test(portText.trim()) || !Number.isInteger(port) || port < 1 || port > 65535)
    throw new Error('Enter a port from 1 to 65535')
  const origins = new Set<string>()
  for (const item of originsText.split(',')) {
    const value = item.trim()
    if (!value) continue
    try {
      const url = new URL(value)
      if (
        !['http:', 'https:'].includes(url.protocol) ||
        url.username ||
        url.password ||
        url.pathname !== '/' ||
        url.href.includes('?') ||
        url.href.includes('#') ||
        url.origin === 'null'
      )
        throw new Error()
      origins.add(url.origin)
    } catch {
      throw new Error('Enter exact http:// or https:// origins without paths.')
    }
  }
  return { enabled: true, port, allowedOrigins: [...origins] }
}

function initialSettings(raw: string | null, defaults: ManagedDaemonSettings) {
  const saved =
    raw === null
      ? {
          enabled: !!defaults.exposure,
          port: defaults.exposure?.port ?? defaults.listenerPort ?? 34123,
          allowedOrigins: defaults.exposure?.allowedOrigins ?? defaults.allowedOrigins,
        }
      : JSON.parse(raw)
  if (
    typeof saved?.enabled !== 'boolean' ||
    typeof saved.port !== 'number' ||
    !Array.isArray(saved.allowedOrigins) ||
    saved.allowedOrigins.some((origin: unknown) => typeof origin !== 'string')
  )
    throw new Error('Invalid listener settings.')
  const credentialId: unknown = saved.credentialId
  if (
    credentialId !== undefined &&
    (typeof credentialId !== 'string' ||
      !/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(credentialId))
  )
    throw new Error('Invalid credential reference.')
  return {
    credentialId,
    settings: {
      ...listenerFields(String(saved.port), saved.allowedOrigins.join(',')),
      enabled: saved.enabled,
    },
  }
}

export function createManagedListener(storage: Storage) {
  const state = proxy<{
    settings: ListenerSettings | null
    uncertain: boolean
    pending: boolean
    error: string | null
  }>({ settings: null, uncertain: false, pending: false, error: null })
  let client: WakuClient | undefined
  let token = ''
  let credentialId: string | undefined
  let generation = 0
  let queue = Promise.resolve()
  let settings: ListenerSettings | undefined
  let unsaved = false
  function save(next: ListenerSettings) {
    try {
      storage.write(JSON.stringify({ ...next, credentialId }))
      unsaved = false
    } catch {
      unsaved = true
      state.error = 'Could not save daemon access for the next launch.'
    }
  }
  function run(work: () => Promise<void>) {
    const next = queue.then(work)
    queue = next.catch(() => {})
    return next
  }
  async function loadCredential() {
    if (!credentialId || token) return
    const stored = await storage.credentials?.get(credentialId)
    if (!stored?.trim()) throw new Error('Missing listener credential.')
    token = stored
  }
  async function configure(target: WakuClient, next: ListenerSettings, credential = token) {
    const response = await target.request({
      type: 'setDaemonExposure',
      exposure: next.enabled
        ? { port: next.port, allowedOrigins: next.allowedOrigins, token: credential }
        : null,
    })
    if (response.type !== 'exposure' || response.port !== (next.enabled ? next.port : null))
      throw new Error('Unexpected daemon listener response.')
  }
  function restore(target: WakuClient, defaults: ManagedDaemonSettings) {
    const epoch = ++generation
    client = target
    state.pending = true
    return run(async () => {
      if (epoch !== generation) return
      if (!credentialId) token = defaults.exposure?.token ?? defaults.token
      try {
        const reconnect = !!settings
        if (!unsaved) state.error = null
        try {
          if (!settings) {
            const initial = initialSettings(storage.read(), defaults)
            credentialId = initial.credentialId
            if (credentialId) token = ''
            settings = initial.settings
          }
        } catch {
          settings = { enabled: false, port: 34123, allowedOrigins: [] }
          state.error = 'Invalid listener preferences. Network access is off.'
        }
        if (settings.enabled || reconnect) {
          try {
            if (settings.enabled && !token) await loadCredential()
            if (epoch !== generation) return
            await configure(target, settings)
          } catch (error) {
            if (epoch !== generation) return
            if (!settings.enabled) throw error
            // A port collision should not take down the local workspace.
            const off = { ...settings, enabled: false }
            await configure(target, off)
            settings = off
            state.error = 'Could not restore the listener. Network access is off.'
          }
        }
        if (epoch !== generation) return
        state.uncertain = false
        state.settings = settings
      } catch {
        state.error = 'Could not restore daemon listener settings.'
        throw new Error(state.error)
      } finally {
        if (epoch === generation) state.pending = false
      }
    }).then(() => epoch === generation)
  }
  function apply(target: WakuClient, enabled: boolean, port: string, origins: string) {
    if (target !== client || !settings || state.pending || !target.connected)
      return Promise.resolve()
    let next: ListenerSettings
    try {
      next = enabled ? listenerFields(port, origins) : { ...settings, enabled: false }
    } catch (error) {
      state.error = (error as Error).message
      return Promise.resolve()
    }
    const previous = settings
    const epoch = generation
    state.pending = true
    state.error = null
    // Remember a disable before sending it. A lost acknowledgement must
    // never cause the next control connection to reopen the listener.
    if (!enabled) {
      settings = next
      save(next)
    }
    return run(async () => {
      if (epoch !== generation) return
      try {
        if (enabled && !token) {
          try {
            await loadCredential()
          } catch {
            state.error = 'Could not read the listener token from Keychain.'
            return
          }
          if (epoch !== generation) return
        }
        await configure(target, next)
        // Reconnects wait for the in-flight change and use its result.
        settings = next
        state.uncertain = false
        state.settings = next
        if (enabled) save(next)
      } catch {
        if (epoch !== generation) return
        state.uncertain = true
        state.error =
          'Could not confirm that network access is off. Retry disconnecting the listener.'
        if (enabled) {
          // A missing reply may follow a successful bind. Restore the last
          // confirmed configuration before reporting the change as rejected.
          try {
            await configure(target, previous)
            state.uncertain = false
            state.settings = previous
            state.error = 'Could not update daemon access.'
          } catch {
            // Keep the disable control accessible until a reply confirms closure.
            state.uncertain = true
            state.settings = next
            state.error = 'Listener status is unknown. Turn off network access to retry.'
          }
        }
      } finally {
        if (epoch === generation) state.pending = false
      }
    })
  }
  function credential(target: WakuClient) {
    if (
      target !== client ||
      !target.connected ||
      !settings?.enabled ||
      state.pending ||
      state.uncertain
    )
      return null
    return token
  }
  function regenerate(target: WakuClient, port: string, origins: string) {
    const keys = storage.credentials
    if (!keys || !credential(target) || !settings) return Promise.resolve()
    let next: ListenerSettings
    try {
      next = listenerFields(port, origins)
    } catch (error) {
      state.error = (error as Error).message
      return Promise.resolve()
    }
    const previous = settings
    const epoch = generation
    const oldId = credentialId
    state.pending = true
    state.error = null
    return run(async () => {
      let staged: string | undefined
      let sent = false
      try {
        if (epoch !== generation) return
        const id = crypto.randomUUID()
        const replacement = crypto.randomUUID()
        await keys.set(id, replacement)
        staged = id
        if (epoch !== generation) return
        sent = true
        await configure(target, next, replacement)
        // Publish the reference only after the daemon accepts the new token.
        storage.write(JSON.stringify({ ...next, credentialId: id }))
        staged = undefined
        credentialId = id
        token = replacement
        settings = next
        state.settings = next
        unsaved = false
        if (oldId) await keys.remove(oldId).catch(() => {})
      } catch {
        state.error = 'Could not regenerate the daemon token.'
        if (sent && epoch === generation) {
          try {
            await configure(target, previous)
          } catch {
            state.uncertain = true
            state.error = 'Token change could not be confirmed. Turn off network access to retry.'
          }
        }
      } finally {
        if (staged) await keys.remove(staged).catch(() => {})
        if (epoch === generation) state.pending = false
      }
    })
  }
  return { state: readonly(state), restore, apply, credential, regenerate }
}
export type ManagedListener = ReturnType<typeof createManagedListener>
