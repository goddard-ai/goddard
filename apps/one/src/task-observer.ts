import type { SequencedEvent, WakuClient } from '@waku/client'

type ObserverOptions = {
  onEvent: (event: SequencedEvent) => void
  onError: (error: Error) => void
  onRuntimeRetired?: () => void
  onRuntime?: (runtimeId: string, supportsUserInputActions: boolean, supportsSteer: boolean) => void
  allowUnfiltered?: boolean
}

type Owner = { task: string | null; stop(): void }
const owners = new WeakMap<WakuClient, Owner>()
const retained = new WeakMap<WakuClient, Map<string, Owner>>()
const generations = new WeakMap<WakuClient, number>()

/** Owns one interest. The consumer must reconcile the snapshot and buffered events. */
export function createTaskObserver(client: WakuClient, options: ObserverOptions) {
  return createObserver(client, options)
}

// SetTaskView generations are fenced per connection and session. Keep a
// single interactive owner, with independent compact views for other tasks.
export function observeRetainedTask(client: WakuClient, task: string, changed: () => void) {
  if (
    !client.connected ||
    !client.runtimeEventsEnabled ||
    !client.taskViewsAvailable ||
    !client.transcriptWindowsAvailable ||
    owners.get(client)?.task === task
  )
    return
  const observer = createObserver(
    client,
    {
      onEvent: changed,
      onError: () => {},
    },
    task,
  )
  return {
    stop: observer.stop,
    ready: observer.select(task),
  }
}

function createObserver(client: WakuClient, options: ObserverOptions, background?: string) {
  if (!client.runtimeEventsEnabled) throw new Error('Runtime events must be enabled before observing a task.')
  const interests = retained.get(client) ?? new Map<string, Owner>()
  retained.set(client, interests)
  if (background) interests.get(background)?.stop()
  else owners.get(client)?.stop()
  let selection = 0
  // Generation 1 is used by the connection's initial empty interest set.
  const nextGeneration = () => {
    const next = (generations.get(client) ?? 1) + 1
    generations.set(client, next)
    return next
  }
  let active: { task: string; runtime: string; unsubscribe: () => void } | undefined

  function release() {
    const previous = active
    active = undefined
    if (!previous) return
    previous.unsubscribe()
    if (!client.connected || !client.taskViewsAvailable) return
    const requestGeneration = nextGeneration()
    void client
      .request(
        {
          type: 'setTaskView',
          detail: false,
          generation: requestGeneration,
          payloads: { kind: 'compact' },
        },
        previous.task,
        previous.runtime,
        { timeoutMs: 5000 },
      )
      .then((response) => {
        if (response.type !== 'ack') throw new Error('The daemon rejected task view release.')
      })
      // The owner has already moved on; a late release failure belongs to
      // the previous selection and must not replace the new task's state.
      .catch(() => {})
  }

  async function select(
    task: string | null,
    replacements = 0,
  ): Promise<'attached' | 'idle' | 'unsupported' | 'superseded'> {
    if ((background ? interests.get(background) : owners.get(client)) !== observer) return 'superseded'
    if (task && !background) interests.get(task)?.stop()
    observer.task = task
    const request = ++selection
    release()
    if (!task) return 'idle'
    if (!client.taskViewsAvailable && !options.allowUnfiltered) return 'unsupported'
    let response
    try {
      response = await client.request({ type: 'attachSession' }, task, undefined, {
        timeoutMs: 5000,
      })
    } catch (cause) {
      if (request !== selection) return 'superseded'
      throw cause
    }
    if (request !== selection) return 'superseded'
    if (response.type !== 'sessionRuntime')
      throw new Error('The daemon returned an invalid runtime attachment.')
    if (!response.runtimeId) return 'idle'
    const entry = { task, runtime: response.runtimeId, unsubscribe: () => {} }
    active = entry
    options.onRuntime?.(entry.runtime, response.supportsUserInputActions, response.supportsSteer)
    entry.unsubscribe = client.subscribe(task, entry.runtime, (event) => {
      if (active !== entry || request !== selection) return
      options.onEvent(event)
    })
    if (active !== entry || request !== selection) {
      entry.unsubscribe()
      return 'superseded'
    }
    try {
      if (client.taskViewsAvailable) {
        const payloads = client.transcriptWindowsAvailable
          ? { kind: 'compact' as const }
          : { kind: 'all' as const }
        const result = await client.request(
          { type: 'setTaskView', detail: true, generation: nextGeneration(), payloads },
          task,
          entry.runtime,
          { timeoutMs: 5000 },
        )
        if (request !== selection || active !== entry) return 'superseded'
        if (result.type !== 'ack') throw new Error('The daemon rejected task view setup.')
      }
      // SetTaskView may acknowledge after the runtime has already retired.
      const current = await client.request({ type: 'attachSession' }, task, undefined, {
        timeoutMs: 5000,
      })
      if (request !== selection || active !== entry) return 'superseded'
      if (current.type !== 'sessionRuntime')
        throw new Error('The daemon returned an invalid runtime attachment.')
      if (current.runtimeId !== entry.runtime) {
        release()
        options.onRuntimeRetired?.()
        if (!current.runtimeId) return 'idle'
        if (replacements >= 3) throw new Error('The task runtime changed repeatedly. Retry attachment.')
        return select(task, replacements + 1)
      }
      options.onRuntime?.(entry.runtime, current.supportsUserInputActions, current.supportsSteer)
      return 'attached'
    } catch (cause) {
      if (active === entry) release()
      if (request !== selection) return 'superseded'
      throw cause
    }
  }

  const observer = {
    task: null as string | null,
    select,
    stop: () => {
      selection++
      release()
      if (background && interests.get(background) === observer) interests.delete(background)
      if (owners.get(client) === observer) owners.delete(client)
    },
  }
  if (background) interests.set(background, observer)
  else owners.set(client, observer)
  return observer
}
