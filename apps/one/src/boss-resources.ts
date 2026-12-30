import {
  bossRequest,
  type Reservation,
  type ResourceSet,
  type ResourceStatus,
  type WakuClient,
} from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'

export const pools = ['desktop_input', 'native_builds', 'resident_devices'] as const
export type Pool = (typeof pools)[number]

export function resourceNames(set: ResourceSet, locale: DesktopLocale) {
  return pools
    .filter((pool) => set[pool] > 0 && (pool !== 'resident_devices' || !set.exclusive.length))
    .map((pool) => desktopText(locale, `resources.${pool}`))
    .concat(set.exclusive)
    .join(', ')
}

export function resourceDuration(seconds: number) {
  const minutes = Math.floor(seconds / 60)
  return minutes >= 60
    ? Math.floor(minutes / 60) + 'h ' + (minutes % 60) + 'm'
    : minutes
      ? minutes + 'm'
      : seconds + 's'
}

export function resourceGroups(status: ResourceStatus) {
  // Released workloads and their devices can still hold real capacity.
  const held = status.reservations.filter((row) => row.granted_at != null)
  return {
    groups: pools.map((pool) => {
      const holders = held.filter((row) => row.resources[pool] > 0)
      const used = holders.reduce((total, row) => total + row.resources[pool], 0)
      const total = status.policy[pool]
      return { pool, holders, used, total, blocked: used >= total }
    }),
    exclusive: held.filter((row) => !row.resources.resident_devices && row.resources.exclusive.length),
    pending: status.reservations.filter(
      (row) => row.granted_at == null && !row.cancelled && !row.released,
    ),
  }
}

export function clearable(row: Reservation) {
  return (
    row.granted_at != null &&
    row.admission == null &&
    row.workload_pid != null &&
    row.workload_started != null
  )
}

// Duration advances while the warning is open. Neither the workload nor its
// displayed purpose or claims may change under the user's confirmation.
export function matchesReservation(status: ResourceStatus | null, target: Reservation) {
  const row = status?.reservations.find((item) => item.id === target.id)
  return (
    !!row &&
    clearable(row) &&
    row.task === target.task &&
    row.purpose === target.purpose &&
    row.workload_pid === target.workload_pid &&
    row.workload_started === target.workload_started &&
    row.granted_at === target.granted_at &&
    pools.every((pool) => row.resources[pool] === target.resources[pool]) &&
    JSON.stringify(row.resources.exclusive) === JSON.stringify(target.resources.exclusive)
  )
}

function handoff(previous: ResourceStatus, next: ResourceStatus, id: string) {
  const released = previous.reservations.find((row) => row.id === id)
  if (!released) return
  const queued = new Set(
    previous.reservations.filter((row) => row.granted_at == null).map((row) => row.id),
  )
  return next.reservations.find(
    (row) =>
      queued.has(row.id) &&
      row.granted_at != null &&
      !row.released &&
      pools.some((pool) => released.resources[pool] > 0 && row.resources[pool] > 0),
  )
}

type Notice =
  | { type: 'stopping' | 'cleared' | 'still_held' }
  | { type: 'handoff'; purpose: string }
  | { type: 'failed'; message: string }
type View = {
  status: ReturnType<typeof ref<ResourceStatus>> | null
  error: string | null
  notice: Notice | null
  busy: boolean
  fresh: boolean
}

export function resourceMonitor(
  client: WakuClient,
  current: () => boolean,
  locale: () => DesktopLocale,
  now = () => performance.now(),
  schedule = (refresh: () => void, delay: number) => {
    const timer = setTimeout(refresh, delay)
    return () => clearTimeout(timer)
  },
) {
  const state = proxy<View>({ status: null, error: null, notice: null, busy: false, fresh: false })
  let clearing: { id: string; since: number } | null = null
  let mutation = 0
  let sending = false
  let watching = false
  let visit = 0
  const unavailable = () => desktopText(locale(), 'resources.unavailable')
  const disconnected = () => desktopText(locale(), 'boss.unreachable')
  const connected = () => client.connected && current()
  async function poll() {
    if (sending || !watching) return
    if (!connected()) {
      state.error = disconnected()
      return
    }
    const version = mutation
    const generation = visit
    const active = () => generation === visit && version === mutation
    try {
      const result = await bossRequest(client, { type: 'resourceStatus' })
      if (!active()) return
      if (!connected()) throw new Error(disconnected())
      if (result.type !== 'resources') throw new Error(unavailable())
      const { status } = result
      if (clearing) {
        const { id, since } = clearing
        if (!status.reservations.some((row) => row.id === id && row.granted_at != null)) {
          const next = state.status && handoff(state.status, status, id)
          state.notice = next ? { type: 'handoff', purpose: next.purpose } : { type: 'cleared' }
          clearing = null
        } else if (now() - since >= 10000) {
          state.notice = { type: 'still_held' }
          clearing = null
        }
        state.busy = !!clearing
      }
      state.status = ref(status)
      state.error = null
      state.fresh = true
    } catch (cause) {
      if (active()) state.error = cause instanceof Error ? cause.message : unavailable()
    }
  }

  function watch() {
    const generation = ++visit
    watching = true
    state.fresh = false
    let cancel: (() => void) | undefined
    async function refresh() {
      await poll()
      if (generation === visit) cancel = schedule(refresh, 2000)
    }
    void refresh()
    return () => {
      cancel?.()
      if (generation !== visit) return
      visit++
      watching = false
      state.fresh = false
    }
  }

  async function clear(target: Reservation) {
    if (
      !watching ||
      !state.fresh ||
      state.busy ||
      state.error != null ||
      !connected() ||
      !matchesReservation(state.status, target)
    )
      return
    // A poll started before this write must not restore the old reservation.
    mutation++
    sending = true
    state.busy = true
    state.notice = { type: 'stopping' }
    try {
      const reply = await bossRequest(client, { type: 'clearResourceLock', reservationId: target.id })
      if (!connected()) throw new Error(disconnected())
      if (reply.type !== 'resources') throw new Error(unavailable())
      state.status = ref(reply.status)
      clearing = { id: target.id, since: now() }
    } catch (cause) {
      state.notice = { type: 'failed', message: cause instanceof Error ? cause.message : unavailable() }
      state.busy = false
    } finally {
      sending = false
    }
  }
  return { state, watch, clear }
}
