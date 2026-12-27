import type { RuntimeEventCursor, SequencedEvent } from '@waku/client'
import { utf8Length } from './utf8'

type Options = {
  onEvent: (event: SequencedEvent) => void | 'defer'
  onResnapshot: (reason: string) => void
  taskView?: RuntimeEventCursor
  onCoveredSettlement?: () => void
  maxEvents?: number
  maxBytes?: number
}

/**
 * Hold runtime events while a bounded transcript snapshot loads. The caller
 * installs its persisted event cursor, then receives only later events. A
 * cursor or epoch mismatch requires a fresh snapshot, never a guessed merge.
 */
export function createRuntimeHandoff(taskId: string, runtimeId: string, options: Options) {
  let phase: 'buffering' | 'live' | 'invalid' = 'buffering'
  let cursor: RuntimeEventCursor | null = null
  let buffered: SequencedEvent[] = []
  let bufferedBytes = 0
  let retrying = false
  let attentionLive = false
  let coveredSequence = options.taskView?.sequence ?? 0
  const maxEvents = options.maxEvents ?? 2048
  const maxBytes = options.maxBytes ?? 4 * 1024 * 1024

  function invalidate(reason: string) {
    if (phase === 'invalid') return
    phase = 'invalid'
    cursor = null
    buffered = []
    bufferedBytes = 0
    options.onResnapshot(reason)
  }

  function deliver(event: SequencedEvent, replayControl = false) {
    if (!cursor || event.epoch !== cursor.epoch) {
      invalidate('The daemon event epoch changed.')
      return
    }
    if (event.sequence <= cursor.sequence && !isAttention(event) && !replayControl) return
    if (event.sequence > cursor.sequence)
      cursor = { runtime_id: runtimeId, epoch: event.epoch, sequence: event.sequence }
    apply(event)
  }

  function isAttention({ event }: SequencedEvent) {
    return event.kind === 'permission' || event.kind === 'userInputRequested' ||
      event.kind === 'requestSettled'
  }

  function apply(event: SequencedEvent) {
    try {
      return options.onEvent(event)
    } catch {
      invalidate('A runtime event could not be applied.')
    }
  }

  function accept(event: SequencedEvent) {
    if (phase === 'invalid' || event.sessionId !== taskId || event.runtimeId !== runtimeId) return
    if (phase === 'live') return deliver(event)
    if (attentionLive) {
      if (event.epoch !== options.taskView?.epoch) {
        invalidate('The daemon event epoch changed.')
        return
      }
      if (isAttention(event)) {
        if (apply(event) !== 'defer') return
        attentionLive = false
      }
    }
    const bytes = utf8Length(JSON.stringify(event))
    if (buffered.length >= maxEvents || bufferedBytes + bytes > maxBytes) {
      invalidate('Too many runtime events arrived while loading the transcript.')
      return
    }
    buffered.push(event)
    bufferedBytes += bytes
  }

  function outsideWindow(item: SequencedEvent) {
    const { event } = item
    return isAttention(item) || event.kind === 'backgroundWork' ||
      event.kind === 'sandboxSetup' || event.kind === 'planUsageUpdated' ||
      event.kind === 'computerUseUpdated' || event.kind === 'localizedNotice'
  }

  // A latest-window read flushes the task's projection. Compact the overlap
  // immediately before that read so events during the backoff are covered too.
  function beginRead() {
    if (!retrying || phase !== 'buffering') return
    retrying = false
    if (buffered.some((event) => event.epoch !== options.taskView?.epoch)) {
      invalidate('The daemon event epoch changed.')
      return
    }
    if (buffered.some(({ event }) =>
      event.kind === 'turnFinished' || event.kind === 'processExited' || event.kind === 'turnCancelled',
    )) options.onCoveredSettlement?.()
    for (const event of buffered) {
      if (!outsideWindow(event)) coveredSequence = Math.max(coveredSequence, event.sequence)
    }
    buffered = buffered.filter(outsideWindow)
    bufferedBytes = buffered.reduce((size, event) => size + utf8Length(JSON.stringify(event)), 0)
  }

  // With no persisted cursor, only a matching task-view subscription gives
  // us a live boundary. Never append deltas that raced the window read.
  function install(snapshotCursor: RuntimeEventCursor | null | undefined) {
    if (phase !== 'buffering') return
    const replayControls = !snapshotCursor
    const view = options.taskView
    if (!snapshotCursor && view?.runtime_id === runtimeId &&
        buffered.every((event) => event.epoch === view.epoch)) {
      if (buffered.some((event) => !outsideWindow(event))) {
        // Requests are absent from transcript history. Release them as soon
        // as a matching window exists, even if text never stops streaming.
        // Keep their order if the window doesn't include the running turn yet.
        attentionLive = true
        const kept: SequencedEvent[] = []
        for (const event of buffered) {
          if (attentionLive && isAttention(event)) {
            const result = apply(event)
            if (phase !== 'buffering') return
            if (result !== 'defer') {
              bufferedBytes -= utf8Length(JSON.stringify(event))
              continue
            }
            attentionLive = false
          }
          kept.push(event)
        }
        buffered = kept
        retrying = true
        return 'retry'
      }
      snapshotCursor = { ...view, sequence: coveredSequence }
    }
    if (
      !snapshotCursor ||
      snapshotCursor.runtime_id !== runtimeId ||
      (view && (view.runtime_id !== runtimeId || view.epoch !== snapshotCursor.epoch)) ||
      buffered.some((event) => event.epoch !== snapshotCursor.epoch)
    ) {
      invalidate('The transcript snapshot has no matching runtime cursor.')
      return
    }
    cursor = { ...snapshotCursor }
    phase = 'live'
    const events = buffered
    buffered = []
    bufferedBytes = 0
    let workSequence = -1
    for (const event of events) {
      if (phase !== 'live') break
      // Unfiltered daemons also send runtime-only work absent from saved windows.
      const work = event.event.kind === 'backgroundWork'
      if (work && event.sequence <= workSequence) continue
      if (work) workSequence = event.sequence
      deliver(event, replayControls || work)
    }
  }

  function stop() {
    phase = 'invalid'
    cursor = null
    buffered = []
    bufferedBytes = 0
  }

  return { accept, beginRead, install, stop }
}
