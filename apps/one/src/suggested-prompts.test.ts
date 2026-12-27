import { expect, test } from 'bun:test'
import {
  createSuggestedPrompts,
  importedPrompts,
  promptRows,
  promptText,
  shortLabel,
} from './suggested-prompts'
import { approvalPrompt } from './plan-approval'
function fixture() {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const legacy = {
    suggested_prompts: { 'approve-plan': 'Custom plan', 'run-tests': '  ' },
    suggested_prompt_labels: { 'approve-plan': 'Ready' },
    suggested_prompt_conditions: { 'approve-plan': 'After review' },
  }
  const prefs = createSuggestedPrompts()
  const imported = importedPrompts(legacy)
  prefs.restore('a', imported, storage)
  return { prefs, storage, legacy, imported }
}
test('all 19 Rust prompt templates have localized text and independent labels', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const rows = promptRows(locale, {})
    expect(rows).toHaveLength(19)
    expect(rows.every((r) => r.title && r.description && r.value.condition)).toBe(true)
  }
  expect(promptText('en', 'approve-plan', {}).prompt).toBe(approvalPrompt(undefined))
  expect(promptText('en', 'approve-plan', {}).label).toBe('Finalize plan')
  expect(shortLabel('first\nsecond')).toBe('first second…')
  expect(shortLabel('😀'.repeat(97))).toBe('😀'.repeat(96) + '…')
})
test('per-profile resets override a fresh Rust import without freezing translated defaults', () => {
  const { prefs, storage, legacy, imported } = fixture()
  const read = () => promptText('en', 'approve-plan', prefs.state.overrides)
  expect(read()).toEqual({
    label: 'Ready',
    condition: 'After review',
    prompt: approvalPrompt(legacy),
  })
  expect(prefs.state.overrides['run-tests']).toBeUndefined()
  expect(prefs.save('en', 'approve-plan', null, storage)).toBe('')
  prefs.restore('a', imported, storage)
  expect(read()).toEqual(promptText('en', 'approve-plan', {}))
  expect(prefs.save('en', 'approve-plan', { ...read(), label: '  Go  ' }, storage)).toBe('')
  prefs.restore('a', imported, storage)
  expect(prefs.state.overrides['approve-plan']).toEqual({ label: 'Go' })
  expect(promptText('ja', 'approve-plan', prefs.state.overrides).prompt).toBe(
    promptText('ja', 'approve-plan', {}).prompt,
  )
  prefs.restore('b', imported, storage)
  expect(read().label).toBe('Ready')
})
test('validation and storage failures leave all three fields unchanged', () => {
  const { prefs, storage } = fixture()
  const before = promptText('en', 'approve-plan', prefs.state.overrides)
  const duplicate = promptText('en', 'commit-changes', {}).prompt.toUpperCase()
  for (const patch of [
    { label: ' ' },
    { label: 'a'.repeat(97) },
    { condition: 'x'.repeat(2001) },
    { condition: '' },
    { prompt: '' },
    { prompt: 'x'.repeat(2001) },
    { prompt: ' ' + duplicate + ' ' },
  ]) {
    expect(prefs.save('en', 'approve-plan', { ...before, ...patch }, storage)).not.toBe('')
  }
  expect(
    prefs.save('en', 'approve-plan', null, {
      ...storage,
      setItem() {
        throw Error()
      },
    }),
  ).not.toBe('')
  expect(promptText('en', 'approve-plan', prefs.state.overrides)).toEqual(before)
  expect(
    prefs.save(
      'en',
      'approve-plan',
      { label: 'a'.repeat(96), prompt: 'x'.repeat(2000), condition: 'z'.repeat(2000) },
      storage,
    ),
  ).toBe('')
  expect(
    promptRows('en', prefs.state.overrides).find((r) => r.id === 'approve-plan')?.description,
  ).toBe('x'.repeat(120) + '…')
})
