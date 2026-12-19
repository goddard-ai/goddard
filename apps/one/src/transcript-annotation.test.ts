import { expect, test } from 'bun:test'
import { selectedPassage, pinPassage, type TranscriptSelection } from './transcript-annotation'
import { annotationQuote } from './annotation-submission'

test('pins only one assistant row and retains the exact selected UTF-8 bytes across draft saves', () => {
  const row = { getAttribute: () => 'assistant' }
  const endpoint = (target: unknown) => ({ nodeType: 3, parentElement: { closest: () => target } })
  const owner = { contains: (target: unknown) => target === row } as unknown as HTMLElement
  const text = 'café\n\n😀'
  const selection = {
    anchorNode: endpoint(row),
    focusNode: endpoint(row),
    rangeCount: 1,
    isCollapsed: false,
    toString: () => text,
  } as unknown as TranscriptSelection
  const passage = selectedPassage(selection, owner)!
  const first = pinPassage([], passage, 'why?')
  const next = pinPassage([{ ...first, id: 42 }], passage, 'again')
  expect(next.id).toBe(43)
  expect(next.spans[0]?.row).toBe('message-assistant')
  expect(annotationQuote(JSON.parse(JSON.stringify(next)))).toBe(text)
  expect(selectedPassage({ ...selection, isCollapsed: true }, owner)).toBeNull()
  for (const other of [{}, null]) {
    expect(
      selectedPassage(
        { ...selection, focusNode: endpoint(other) } as unknown as TranscriptSelection,
        owner,
      ),
    ).toBeNull()
  }
})
