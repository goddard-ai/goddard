import { expect, test } from 'bun:test'
import type { SequencedEvent } from '@waku/client'
import { createRuntimeHandoff } from './runtime-handoff'

const view = { runtime_id: 'runtime', epoch: 'epoch', sequence: 7 }
function event(sequence: number, kind: string, epoch = view.epoch): SequencedEvent {
  return {
    sessionId: 'task', runtimeId: 'runtime', epoch, sequence,
    event: { kind, payload: 'fixture' },
  } as SequencedEvent
}

function fixture(taskView: typeof view | undefined) {
  const seen: number[] = []
  const failures: string[] = []
  const settled: boolean[] = []
  const handoff = createRuntimeHandoff('task', 'runtime', {
    taskView,
    onEvent: (item) => { seen.push(item.sequence) },
    onResnapshot: (reason) => failures.push(reason),
    onCoveredSettlement: () => settled.push(true),
  })
  return { handoff, seen, failures, settled }
}

test('a cursorless task view replays pending controls and accepts subsequent live output', () => {
  const { handoff, seen, failures } = fixture(view)
  handoff.accept(event(8, 'permission'))
  handoff.accept(event(9, 'requestSettled'))
  handoff.accept(event(10, 'userInputRequested'))
  handoff.install(null)
  handoff.accept(event(11, 'textDelta'))
  handoff.accept(event(11, 'textDelta'))
  expect(seen).toEqual([8, 9, 10, 11])
  expect(failures).toEqual([])
})

test('a racing delta triggers another window read without dropping controls or duplicating text', () => {
  const { handoff, seen, failures, settled } = fixture(view)
  handoff.accept(event(8, 'textDelta'))
  handoff.accept(event(9, 'permission'))
  expect(handoff.install(undefined)).toBe('retry')
  expect(seen).toEqual([9])
  handoff.accept(event(10, 'textDelta'))
  handoff.beginRead()
  handoff.accept(event(11, 'requestSettled'))
  handoff.accept(event(12, 'turnFinished'))
  expect(handoff.install(undefined)).toBe('retry')
  expect(seen).toEqual([9, 11])
  handoff.beginRead()
  handoff.install(null)
  handoff.accept(event(10, 'textDelta'))
  expect(seen).toEqual([9, 11])
  expect(settled).toEqual([true])
  expect(failures).toEqual([])
})

test('cursorless fallback requires a matching task view and fails closed on epoch changes', () => {
  for (const marker of [undefined, { ...view, runtime_id: 'other' }, { ...view, epoch: 'other' }]) {
    const { handoff, failures, seen } = fixture(marker)
    handoff.accept(event(8, 'permission'))
    handoff.install(null)
    expect(failures).toHaveLength(1)
    expect(seen).toEqual([])
  }
  const { handoff, failures, seen } = fixture(view)
  handoff.accept(event(8, 'textDelta'))
  expect(handoff.install(null)).toBe('retry')
  handoff.accept(event(9, 'permission', 'replacement'))
  handoff.beginRead()
  handoff.install(null)
  expect(failures).toHaveLength(1)
  expect(seen).toEqual([])
})

test('persisted transcript cursors take precedence over the task view', () => {
  const { handoff, failures, seen } = fixture(view)
  handoff.accept(event(8, 'textDelta'))
  handoff.accept(event(9, 'permission'))
  handoff.accept(event(10, 'textDelta'))
  handoff.install({ ...view, sequence: 9 })
  expect(seen).toEqual([9, 10])
  expect(failures).toEqual([])
})

test('a saved cursor from another epoch cannot override an active view before events arrive', () => {
  const { handoff, seen, failures } = fixture(view)
  handoff.install({ ...view, epoch: 'retired' })
  handoff.accept(event(8, 'permission'))
  expect(seen).toEqual([])
  expect(failures).toHaveLength(1)
})

test('a question and its settlement stay live across repeated overlapping reads', () => {
  const { handoff, seen, failures } = fixture(view)
  handoff.accept(event(8, 'textDelta'))
  expect(handoff.install(null)).toBe('retry')
  handoff.beginRead()
  handoff.accept(event(9, 'userInputRequested'))
  expect(seen).toEqual([9])
  handoff.accept(event(10, 'textDelta'))
  expect(handoff.install(null)).toBe('retry')
  handoff.accept(event(11, 'requestSettled'))
  expect(seen).toEqual([9, 11])
  handoff.beginRead()
  handoff.install({ ...view, sequence: 11 })
  expect(seen).toEqual([9, 11])
  expect(failures).toEqual([])
})

test('a request awaiting its turn stays ordered with later settlement and replacement', () => {
  const seen: number[] = []
  let ready = false
  const handoff = createRuntimeHandoff('task', 'runtime', {
    taskView: view,
    onResnapshot: (reason) => { throw new Error(reason) },
    onEvent: (item) => {
      if (!ready && item.event.kind === 'permission') return 'defer'
      seen.push(item.sequence)
    },
  })
  handoff.accept(event(8, 'textDelta'))
  handoff.accept(event(9, 'permission'))
  expect(handoff.install(null)).toBe('retry')
  handoff.accept(event(10, 'requestSettled'))
  handoff.accept(event(11, 'userInputRequested'))
  expect(seen).toEqual([])
  handoff.beginRead()
  ready = true
  handoff.accept(event(12, 'textDelta'))
  expect(handoff.install(null)).toBe('retry')
  expect(seen).toEqual([9, 10, 11])
  handoff.beginRead()
  handoff.install(null)
  expect(seen).toEqual([9, 10, 11])
})

test('unfiltered snapshots cover transcript text but never duplicate or swallow restored work', () => {
  const { handoff, seen, failures } = fixture(undefined)
  handoff.accept(event(4, 'backgroundWork'))
  handoff.accept(event(5, 'textDelta'))
  handoff.accept(event(6, 'backgroundWork'))
  handoff.accept(event(6, 'backgroundWork'))
  handoff.install(view)
  handoff.accept(event(6, 'backgroundWork'))
  handoff.accept(event(8, 'backgroundWork'))
  expect(seen).toEqual([4, 6, 8])
  expect(failures).toEqual([])
})
