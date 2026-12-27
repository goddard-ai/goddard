import { expect, test } from 'bun:test'
import { avatarTables } from '../scripts/avatar-tables'
import tables from './avatar-tables.json'
import { agentSelection, avvvatarsSelection, senderAvatar } from './sender-avatar'
import { createMascotPack } from './mascot-catalog'

function checksum(text: string) {
  let hash = 0x811c9dc5
  for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 0x01000193)
  return hash >>> 0
}

test('avatar tables match the vendored desktop catalogs and license notices', async () => {
  expect(JSON.stringify(await avatarTables()) === JSON.stringify(tables)).toBe(true)
})

// src/app/boss_moods.rs generated_style_svgs_are_pinned
test('all five generated sender styles match the Rust desktop checksums', () => {
  for (const [style, pinned] of [
    ['diceBear', 0x7564c8be],
    ['gaze', 0x00eaf0f7],
    ['lineFace', 0xc6990950],
    ['agentAvatars', 0x3e13591c],
    ['avvvatars', 0xe2ba1b6b],
  ] as const) {
    expect(checksum(senderAvatar(style, 'test'))).toBe(pinned)
    expect(checksum(senderAvatar(style, 'another'))).not.toBe(pinned)
    for (const seed of ['', 'Felix', '😀', 'x'.repeat(100)]) {
      const source = senderAvatar(style, seed)
      expect(atob(btoa(source)) === source).toBe(true)
      expect(/NaN|undefined/.test(source)).toBe(false)
    }
  }
})

test('the catalog indexes match Rust for UTF-8 and UTF-16 seeds', () => {
  for (const [seed, shape, palette, color, number] of [
    ['test', 584, 14, 5, 18],
    ['Felix', 789, 10, 18, 56],
    ['', 377, 12, 6, 20],
    ['😀', 677, 14, 0, 2],
  ] as const) {
    expect(agentSelection(seed)).toEqual({ shape, palette })
    expect(avvvatarsSelection(seed)).toEqual({ color, shape: number - 1 })
  }
})

test('concurrent mascot requests share one pack and use stable sorted filenames', async () => {
  let installs = 0
  const select = createMascotPack({
    installed: () => installs > 0,
    install: async () => {
      installs++
    },
    files: () => ['b.webp', 'manifest.json', '../file.webp', 'a.webp'],
  })
  expect(await Promise.all([select('test'), select('test')])).toEqual(['b.webp', 'b.webp'])
  expect(installs).toBe(1)
})

test('a sibling install wins the race, an incomplete pack is retried and an installed pack stays offline', async () => {
  let installed = false,
    attempts = 0
  const select = createMascotPack({
    installed: () => installed,
    install: async () => {
      attempts++
      installed = attempts === 2
      throw new Error('unavailable')
    },
    files: () => ['a.webp'],
  })
  await expect(select('a')).rejects.toThrow('unavailable')
  expect(await select('a')).toBe('a.webp')
  expect(await select('b')).toBe('a.webp')
  expect(attempts).toBe(2)
  const cached = createMascotPack({
    installed: () => true,
    install: async () => {
      throw new Error('unexpected')
    },
    files: () => ['one.webp'],
  })
  expect(await cached('a')).toBe('one.webp')
})
