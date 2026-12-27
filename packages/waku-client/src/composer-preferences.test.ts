import { expect, test } from 'bun:test'
import {
  readComposerPreferences,
  rememberComposerSession,
  writeComposerPreferences,
} from './composer-preferences'

test('Copilot, Goose and Muse survive a composer preference round trip', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem(key: string, value: string) {
      data.set(key, value)
    },
  }
  for (const provider of ['copilot', 'goose', 'muse'] as const) {
    const preferences = rememberComposerSession(readComposerPreferences(storage, 'local'), {
      provider,
      model: 'sample',
      reasoning_effort: 'high',
      context_window: null,
      service_tier: null,
    })
    writeComposerPreferences(storage, 'local', preferences)
    expect(readComposerPreferences(storage, 'local')).toEqual(preferences)
  }
})
