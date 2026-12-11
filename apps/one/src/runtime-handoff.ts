import type { RuntimeEventCursor, SequencedEvent } from '@waku/client'
import { utf8Length } from './utf8'

type Options = {
  onEvent: (event: SequencedEvent) => void
  onResnapshot: (reason: string) => void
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

  function deliver(event: SequencedEvent) {
    if (!cursor || event.epoch !== cursor.epoch) {
      invalidate('The daemon event epoch changed.')
      return
    }
    // Attention is ephemeral and is not contained in the transcript window.
    // Replay it even when the persisted transcript cursor has advanced past it.
    const attention =
      event.event.kind === 'permission' ||
      event.event.kind === 'userInputRequested' ||
      event.event.kind === 'requestSettled'
    if (event.sequence <= cursor.sequence && !attention) return
    if (event.sequence > cursor.sequence)
      cursor = { runtime_id: runtimeId, epoch: event.epoch, sequence: event.sequence }
    try {
      options.onEvent(event)
    } catch {
      invalidate('A runtime event could not be applied.')
    }
  }

  function accept(event: SequencedEvent) {
    if (phase === 'invalid' || event.sessionId !== taskId || event.runtimeId !== runtimeId) return
    if (phase === 'live') return deliver(event)
    const bytes = utf8Length(JSON.stringify(event))
    if (buffered.length >= maxEvents || bufferedBytes + bytes > maxBytes) {
      invalidate('Too many runtime events arrived while loading the transcript.')
      return
    }
    buffered.push(event)
    bufferedBytes += bytes
  }

  function install(snapshotCursor: RuntimeEventCursor | null | undefined) {
    if (phase !== 'buffering') return
    if (
      !snapshotCursor ||
      snapshotCursor.runtime_id !== runtimeId ||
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
    for (const event of events) {
      if (phase !== 'live') break
      deliver(event)
    }
  }

  function stop() {
    phase = 'invalid'
    cursor = null
    buffered = []
    bufferedBytes = 0
  }

  return { accept, install, stop }
}
