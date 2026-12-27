import { bossReadFile, bossRequest, type PlanReview, type WakuClient } from '@waku/client'

export type PlanDocument = { content: string; reviewed: PlanReview } | { error: string }

export function planHasContent(document: PlanDocument | null) {
  return !!(document && 'content' in document && document.content.trim())
}

export function watchPlanDocument(
  client: WakuClient,
  session: string,
  publish: (document: PlanDocument) => void,
) {
  return watchBossDocument(
    client,
    async () => {
      const result = await bossRequest(client, { type: 'previewPlan', plan: session })
      if (result.type === 'planPreview')
        return { content: result.content, reviewed: result.reviewed }
      throw new Error(
        result.type === 'planRejected' ? result.error.detail : 'Unexpected daemon response.',
      )
    },
    publish,
  )
}

export type LinkedDocument = { content: string } | { error: string }

export function watchLinkedDocument(
  client: WakuClient,
  path: string,
  publish: (document: LinkedDocument) => void,
) {
  return watchBossDocument(
    client,
    async () => ({ content: await bossReadFile(client, path) }),
    publish,
  )
}

// Task-state broadcasts include Boss document mutations. Coalesce bursts and
// never publish a response superseded by a new revision or connection.
function watchBossDocument<T extends { content: string }>(
  client: WakuClient,
  read: () => Promise<T>,
  publish: (document: T | { error: string }) => void,
) {
  let disposed = false
  let online = false
  let revision = 0
  let request = 0
  let reading = false

  async function refresh() {
    if (disposed || !online) return
    const version = ++revision
    if (reading) return
    reading = true
    const token = ++request
    let next: T | { error: string }
    try {
      next = await read()
    } catch (cause) {
      next = {
        error: cause instanceof Error ? cause.message : 'The design doc could not be loaded.',
      }
    }
    if (disposed || token !== request) return
    reading = false
    if (version !== revision) void refresh()
    else publish(next)
  }
  const unsubscribe = client.subscribeTaskState(() => void refresh())
  const disconnect = client.subscribeConnectionState((status) => {
    if (disposed) return
    const connected = status === 'connected'
    if (connected === online) return
    online = connected
    if (online) void refresh()
    else {
      request++
      reading = false
    }
  })
  return () => {
    disposed = true
    unsubscribe()
    disconnect()
  }
}
