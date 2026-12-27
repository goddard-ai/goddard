import { bossRequest, type PlanReview, type WakuClient } from '@waku/client'

export type PlanDocument = { content: string; reviewed: PlanReview } | { error: string }

export function planHasContent(document: PlanDocument | null) {
  return !!(document && 'content' in document && document.content.trim())
}

// Task-state broadcasts include Boss document mutations. Coalesce bursts and
// never publish a response superseded by a new revision or connection.
export function watchPlanDocument(
  client: WakuClient,
  session: string,
  publish: (document: PlanDocument) => void,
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
    let next: PlanDocument
    try {
      const result = await bossRequest(client, { type: 'previewPlan', plan: session })
      if (result.type === 'planPreview')
        next = { content: result.content, reviewed: result.reviewed }
      else
        next = {
          error:
            result.type === 'planRejected' ? result.error.detail : 'Unexpected daemon response.',
        }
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
