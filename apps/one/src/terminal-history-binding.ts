import { scheduleHistory } from './terminal-history-store'
import { boundedText } from './terminal-scrollback-snapshot'

type HistoryStore = { read(): string | null; save(text: string): void }
type Target = { scope: string; id: string; key: string }
type Restore = { text: string; key: string | null; version: number }
const leases = new Map<string, object>()

/** Combine an earlier saved tail with a live renderer that could not restore it at startup. */
export function mergeTerminalHistory(saved: string, current: string) {
  const previous = boundedText(saved.replace(/\r\n/g, '\n')).replace(/^\n+|\n+$/g, '')
  const live = boundedText(current).replace(/^\n+|\n+$/g, '')
  if (!previous) return live
  if (!live) return previous
  const left = previous.split('\n')
  const right = live.split('\n')
  // Longest line overlap keeps a replayed tail from being saved twice.
  const joined: (string | null)[] = [...right, null, ...left]
  const prefix = new Array<number>(joined.length).fill(0)
  for (let i = 1; i < joined.length; i++) {
    let j = prefix[i - 1]!
    while (j && joined[i] !== joined[j]) j = prefix[j - 1]!
    if (joined[i] === joined[j]) j++
    prefix[i] = j
  }
  const overlap = prefix.at(-1) ?? 0
  return boundedText([...left, ...right.slice(overlap)].join('\n'))
}

/** Rebind history storage without replacing the renderer or its running shell. */
export function createTerminalHistoryBinding(
  options: {
    enabled(): boolean
    finalAllowed(): boolean
    isTargetCurrent(scope: string, id: string): boolean
    readSnapshot(): Promise<unknown>
    open(scope: string, id: string): HistoryStore
    readLegacy(): string
    failed(): void
  },
  interval = 2000,
) {
  let active = true
  let ready = false
  let dirty = false
  let version = 0
  let cleared = false
  let ownerKey: string | null = null
  let target: Target | null = null
  let lease: object | null = null
  let job: ReturnType<typeof scheduleHistory> | undefined
  let base: string | undefined
  let captured = 0
  function owns(expected: Target) {
    return (
      target === expected &&
      lease !== null &&
      leases.get(expected.key) === lease &&
      options.isTargetCurrent(expected.scope, expected.id)
    )
  }
  function release(expected: Target | null, token: object | null) {
    if (expected && token && leases.get(expected.key) === token) leases.delete(expected.key)
  }
  function enabled(expected: Target) {
    return active && owns(expected) && options.enabled()
  }
  function saveSnapshot(expected: Target, text: string) {
    const store = options.open(expected.scope, expected.id)
    if (base === undefined) base = cleared ? '' : (store.read() ?? '')
    store.save(mergeTerminalHistory(base, text))
  }
  function makeJob(expected: Target) {
    job = scheduleHistory(
      {
        enabled: () => ready && enabled(expected),
        read: async () => {
          const atStart = version
          const text = await options.readSnapshot()
          if (!enabled(expected)) return null
          captured = atStart
          if (text === null && version === atStart) dirty = false
          return text
        },
        save: (text) => {
          if (!enabled(expected)) return
          saveSnapshot(expected, text)
          if (version === captured) dirty = false
        },
        failed: options.failed,
      },
      interval,
    )
  }
  function retry() {
    if (dirty && ready && target && enabled(target)) job?.changed()
  }
  function bind(scope: string | null, id: string) {
    if (!active) return
    const key = scope === null ? null : JSON.stringify([scope, id])
    if (key === target?.key || (key === null && target === null)) return
    job?.dispose()
    job = undefined
    release(target, lease)
    target = null
    lease = null
    base = undefined
    if (scope === null) return
    // A running renderer's output belongs to its first owner; a replacement
    // owner must get a fresh renderer rather than inherit this one's history.
    if (ownerKey !== null && ownerKey !== key) return
    ownerKey = key
    target = { scope, id, key: key! }
    lease = {}
    leases.set(target.key, lease)
    makeJob(target)
    dirty = true
    retry()
  }
  return {
    bind,
    changed() {
      if (!active) return
      dirty = true
      version++
      retry()
    },
    cleared() {
      if (!active) return
      cleared = true
      base = ''
      dirty = true
      version++
      job?.dispose()
      if (target) makeJob(target)
      retry()
    },
    retry,
    started() {
      ready = true
      retry()
    },
    initial(): Restore | null {
      if (!active || !options.enabled()) return null
      const current = target
      if (current && !owns(current)) return null
      const saved = current ? options.open(current.scope, current.id).read() : null
      return { text: saved ?? options.readLegacy(), key: current?.key ?? null, version }
    },
    restored(restored: Restore) {
      if (
        active &&
        restored.key !== null &&
        target?.key === restored.key &&
        owns(target) &&
        restored.version === version
      )
        base = ''
    },
    dispose() {
      if (!active) return
      const previous = target
      const token = lease
      const flush = !!previous && dirty && ready && owns(previous) && options.finalAllowed()
      active = false
      job?.dispose()
      job = undefined
      if (!flush || !previous || !token) {
        release(previous, token)
        return
      }
      // A replacement renderer's claim fences this best-effort final snapshot.
      let capture: Promise<unknown>
      try {
        capture = options.readSnapshot()
      } catch {
        release(previous, token)
        return
      }
      // WebKit can disappear before answering an evaluation during teardown.
      const timeout = setTimeout(() => release(previous, token), 5000)
      void capture
        .then((text) => {
          if (typeof text === 'string' && owns(previous) && options.finalAllowed())
            saveSnapshot(previous, text)
        })
        .catch(() => {})
        .finally(() => {
          clearTimeout(timeout)
          release(previous, token)
        })
    },
  }
}
