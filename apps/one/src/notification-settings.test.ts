import { expect, test } from 'bun:test'
import {
  completionSounds,
  notificationCards,
  notificationOverrides,
  saveNotificationEdit,
  soundLabel,
  volumeKey,
} from './notification-settings'

test('only explicitly saved preferences override the desktop profile, scoped by owner', () => {
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => {
      entries.set(key, value)
    },
  }
  const read = () => notificationOverrides('main', storage)
  expect(read()).toEqual({})
  saveNotificationEdit('main', { field: 'notifyWaitingInput', value: false }, storage)
  saveNotificationEdit('main', { field: 'completionSoundVolume', value: 1.7 }, storage)
  saveNotificationEdit('main', { field: 'completionSound', value: 'retro' }, storage)
  saveNotificationEdit('main', { field: 'completionSoundEnabled', value: true }, storage)
  expect(read()).toEqual({
    notifyWaitingInput: false,
    completionSoundVolume: 1.7,
    completionSound: 'retro',
    completionSoundEnabled: true,
  })
  expect(notificationOverrides('debug', storage)).toEqual({})
  for (const key of entries.keys()) {
    if (key.includes('notifyWaitingInput')) entries.set(key, '1')
    if (key.includes('completionSoundVolume')) entries.set(key, '4')
    if (key.endsWith('"completionSound"]')) entries.set(key, '"crystal"')
  }
  expect(read()).toEqual({ completionSoundVolume: 2, completionSoundEnabled: true })
  expect(() =>
    saveNotificationEdit(
      'main',
      { field: 'notifyTurnFinished', value: false },
      {
        setItem() {
          throw Error('full')
        },
      },
    ),
  ).toThrow('full')
})

test('notification search keeps the two desktop card groups and hides detail rows while disabled', () => {
  const fields = (search: string, enabled: boolean) =>
    notificationCards('en', search, enabled).map((group) => group.map((row) => row.field))
  expect(fields('', false)).toEqual([
    ['notifyTurnFinished', 'notifyWaitingInput'],
    ['completionSoundEnabled'],
  ])
  expect(fields('Notifications Volume', true)).toEqual([['completionSoundVolume']])
  expect(fields('volume', false)).toEqual([])
  expect(fields('starred', true)).toEqual([['starredCompletionSound']])
  expect(fields('waiting', true)).toEqual([['notifyWaitingInput']])
  for (const locale of ['ja', 'zh-CN'] as const) {
    const cards = notificationCards(locale, '', true)
    expect(cards.map((group) => group.length)).toEqual([2, 4])
    const label = cards[1]![2]!.label
    expect(
      notificationCards(locale, label, true)
        .flat()
        .map((row) => row.field),
    ).toContain('completionSoundVolume')
  }
})
test('the sound menu excludes Crystal and volume keys cover zero to double volume in twenty steps', () => {
  expect(completionSounds.map(soundLabel)).toEqual(['Bleep', 'Gentle', 'Bubble', 'Chime', 'Retro'])
  expect(soundLabel('crystal')).toBe('Crystal')
  expect(soundLabel('missing')).toBe('Gentle')
  expect(volumeKey(0.04, 'ArrowDown')).toBe(0)
  expect(volumeKey(1.98, 'ArrowRight')).toBe(2)
  expect(volumeKey(1, 'ArrowLeft')).toBe(0.9)
  expect(volumeKey(1, 'ArrowUp')).toBe(1.1)
  expect(volumeKey(1, 'Home')).toBe(0)
  expect(volumeKey(1, 'End')).toBe(2)
  expect(volumeKey(1, 'Escape')).toBeUndefined()
})
