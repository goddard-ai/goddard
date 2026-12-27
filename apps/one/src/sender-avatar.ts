import { encodeUtf8 } from './utf8'
import type { AvatarStyle } from '@waku/client'
import { dicebearAvatar } from './dicebear-avatar'
import tables from './avatar-tables.json'

const span = 4294967296
function hashBytes(value: string) {
  let h = 2166136261
  for (const byte of encodeUtf8(value)) h = Math.imul(h ^ byte, 16777619)
  return h >>> 0
}

export function mascotFile(seed: string, files: readonly string[]) {
  return files[hashBytes(seed) % files.length]!
}

// Agent Avatars uses UTF-16 lengths in a UTF-8 byte stream.
function agentIndex(seed: string, domain: string, length: number) {
  let h = hashBytes(
    ['deterministic-agent-avatars', '1', domain, '7:default', seed.length + ':' + seed, '0'].join(
      '\0',
    ),
  )
  h = Math.imul(h ^ (h >>> 16), 0x85ebca6b)
  h = Math.imul(h ^ (h >>> 13), 0xc2b2ae35)
  h = h ^ (h >>> 16) || 0x9e3779b9
  const limit = span - (span % length)
  do {
    h ^= h << 13
    h ^= h >>> 17
    h ^= h << 5
  } while (h >>> 0 >= limit)
  return (h >>> 0) % length
}

export function agentSelection(seed: string) {
  return {
    shape: agentIndex(seed, 'shape', tables.rows.length),
    palette: agentIndex(seed, 'palette', tables.agent.length / 2),
  }
}

function agentAvatar(seed: string) {
  const { shape, palette } = agentSelection(seed)
  const rows = tables.rows[shape]!
  const cell = (x: number, y: number) => x >= 0 && x < 5 && !!((rows[y] ?? 0) & (1 << (4 - x)))
  let path = ''
  for (let j = 0; j < 4; j++)
    for (let i = 0; i < 5; i++) {
      if (!cell(i, j)) continue
      const up = cell(i, j - 1),
        down = cell(i, j + 1),
        left = cell(i - 1, j),
        right = cell(i + 1, j)
      const tl = !up && !left,
        tr = !up && !right,
        br = !down && !right,
        bl = !down && !left
      const x = 39 + i * 10,
        y = 44 + j * 10
      path += 'M' + (x + (tl ? 2 : 0)) + ' ' + y + 'H' + (x + (tr ? 8 : 10))
      path += tr
        ? 'Q' + (x + 10) + ' ' + y + ' ' + (x + 10) + ' ' + (y + 2)
        : 'L' + (x + 10) + ' ' + y
      path += 'V' + (y + (br ? 8 : 10))
      path += br
        ? 'Q' + (x + 10) + ' ' + (y + 10) + ' ' + (x + 8) + ' ' + (y + 10)
        : 'L' + (x + 10) + ' ' + (y + 10)
      path += 'H' + (x + (bl ? 2 : 0))
      path += bl ? 'Q' + x + ' ' + (y + 10) + ' ' + x + ' ' + (y + 8) : 'L' + x + ' ' + (y + 10)
      path += 'V' + (y + (tl ? 2 : 0))
      path += tl ? 'Q' + x + ' ' + y + ' ' + (x + 2) + ' ' + y : 'L' + x + ' ' + y
      path += 'Z'
    }
  return (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="256" height="256"><circle cx="64" cy="64" r="48" fill="' +
    tables.agent[palette * 2] +
    '"/><path d="' +
    path +
    '" fill="' +
    tables.agent[palette * 2 + 1] +
    '" shape-rendering="geometricPrecision"/></svg>'
  )
}

// The vendored Avvvatars generator needs only the first MT19937 draw.
export function avvvatarsSelection(seed: string) {
  let n = 0xefc8249d
  function mash(input: string) {
    for (let i = 0; i < input.length; i++) {
      let h = 0.02519603282416938 * (n + input.charCodeAt(i))
      n = h >>> 0
      h = (h - n) * n
      n = h >>> 0
      n += (h - n) * span
    }
    return (n >>> 0) / span
  }
  mash(' ')
  let s = mash(' ')
  mash(' ')
  mash(seed)
  s -= mash(seed)
  if (s < 0) s++
  const initial = (s * 10000000) >>> 0
  let word = initial
  let y = initial & 0x80000000
  for (let i = 1; i <= 397; i++) {
    word = Math.imul(1812433253, word ^ (word >>> 30)) + i
    if (i === 1) y |= word & 0x7fffffff
  }
  let first = word ^ (y >>> 1) ^ (y & 1 ? 0x9908b0df : 0)
  first ^= first >>> 11
  first ^= (first << 7) & 0x9d2c5680
  first ^= (first << 15) & 0xefc60000
  first ^= first >>> 18
  const draw = (first >>> 0) / span
  return { color: Math.floor(draw * 20), shape: Math.floor(draw * 60) }
}

function avvvatars(seed: string) {
  const { color, shape } = avvvatarsSelection(seed)
  // All desktop raster buckets are multiples of eight, so half is exact.
  return (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="256" height="256"><circle cx="50" cy="50" r="50" fill="' +
    tables.background[color] +
    '"/><svg x="25" y="25" width="50" height="50" viewBox="0 0 32 32" fill="none" color="' +
    tables.foreground[color] +
    '">' +
    tables.shapes[shape] +
    '</svg></svg>'
  )
}

export function senderAvatar(style: Exclude<AvatarStyle, 'mascots'>, seed: string) {
  if (style === 'agentAvatars') return agentAvatar(seed)
  if (style === 'avvvatars') return avvvatars(seed)
  return dicebearAvatar(style, seed)
}
