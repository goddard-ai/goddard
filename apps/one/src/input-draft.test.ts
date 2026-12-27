import { expect, test } from 'bun:test'
import { answerEnter, inputAnswers } from './input-draft'

const enter = {
  key: 'Enter',
  shiftKey: false,
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  repeat: false,
  defaultPrevented: false,
}

test('the answer field advances with Enter or the platform submit shortcut only', () => {
  for (const mac of [true, false]) {
    const primary = mac ? { metaKey: true } : { ctrlKey: true }
    const other = mac ? { ctrlKey: true } : { metaKey: true }
    expect(answerEnter(enter, false, mac, 'typed')).toBe('advance')
    expect(answerEnter({ ...enter, ...primary }, false, mac, 'typed')).toBe('advance')
    expect(answerEnter({ ...enter, ...other }, false, mac, 'typed')).toBeUndefined()
    expect(answerEnter({ ...enter, shiftKey: true }, false, mac, 'typed')).toBeUndefined()
    expect(answerEnter({ ...enter, altKey: true }, false, mac, 'typed')).toBeUndefined()
    expect(answerEnter(enter, true, mac, 'composing')).toBeUndefined()
    expect(answerEnter({ ...enter, defaultPrevented: true }, false, mac, 'typed')).toBeUndefined()
    expect(answerEnter({ ...enter, key: 'Tab' }, false, mac, 'typed')).toBeUndefined()
    expect(answerEnter({ ...enter, repeat: true }, false, mac, 'typed')).toBe('consume')
    expect(answerEnter(enter, false, mac, '   ')).toBe('consume')
  }
})

test('a typed final answer preserves earlier selections in provider question order', () => {
  expect(
    inputAnswers([{ id: 'target' }, { id: 'note' }], {
      selections: { note: ['stale'], target: ['Worktree', 'Local'] },
      custom: { note: '  review staged changes  ', target: '  ' },
    }),
  ).toEqual([
    { questionId: 'target', answers: ['Worktree', 'Local'] },
    { questionId: 'note', answers: ['review staged changes'] },
  ])
})

test('provider question IDs can match built-in object properties without inventing answers', () => {
  const questions = [{ id: 'constructor' }, { id: 'toString' }, { id: '__proto__' }]
  expect(
    inputAnswers(questions, {
      custom: { constructor: 'typed' },
      selections: { ['__proto__']: ['choice'] },
    }),
  ).toEqual([
    { questionId: 'constructor', answers: ['typed'] },
    { questionId: 'toString', answers: [] },
    { questionId: '__proto__', answers: ['choice'] },
  ])
})
