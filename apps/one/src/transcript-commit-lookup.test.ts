import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  resolveTranscriptCommits,
  transcriptCommitCandidates,
  transcriptCommitLinks,
  transcriptHashKey,
} from './transcript-commit-reference'

const hashes = Array.from({ length: 21 }, (_, index) => (0xabcdef0 + index).toString(16))
function daemon(before: (sha: string) => Promise<void>) {
  const calls: string[] = []
  let active = 0
  let peak = 0
  const client = {
    async request({ operation }: { operation: { sha: string; cwd: string } }) {
      calls.push(operation.cwd + ':' + operation.sha)
      active++
      peak = Math.max(peak, active)
      try {
        await before(operation.sha)
        return {
          type: 'workspace',
          result: { type: 'commitEntry', entry: { sha: operation.sha.padEnd(40, '0') } },
        }
      } finally {
        active--
      }
    },
  } as unknown as WakuClient
  return { client, calls, peak: () => peak }
}

test('links beyond the twelfth candidate survive misses, duplicate mentions and streaming offsets', async () => {
  const source = hashes.join(' ') + ' ABCDEF0'
  const key = transcriptHashKey(transcriptCommitCandidates(source))
  const shifted = 'now: ' + source + ' again abcdef0'
  const candidates = transcriptCommitCandidates(shifted)
  expect(transcriptHashKey(candidates)).toBe(key)
  const f = daemon(async (sha) => {
    if (sha === hashes[1]) throw new Error('unknown')
  })
  let rendered = ''
  await resolveTranscriptCommits(
    f.client,
    '/prior',
    key,
    () => true,
    (entries) => {
      rendered = transcriptCommitLinks(shifted, candidates, entries)
    },
  )
  expect(f.calls).toHaveLength(hashes.length)
  expect(f.peak()).toBe(2)
  expect(rendered).toContain('[abcdef0](goddard-commit:abcdef0) abcdef1 ')
  expect(rendered).toContain('[abcdf04](goddard-commit:abcdf04)')
  expect(rendered).toEndWith(
    '[ABCDEF0](goddard-commit:abcdef0) again [abcdef0](goddard-commit:abcdef0)',
  )
})

test('a retired lookup waiting on another row never sends or publishes and a different host stays independent', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  const f = daemon(() => gate)
  const other = daemon(async () => {})
  const key = hashes.join(',')
  let active = true
  const published: string[] = []
  const run = (client: WakuClient, cwd: string) =>
    resolveTranscriptCommits(
      client,
      cwd,
      key,
      () => active || cwd !== '/old',
      () => published.push(cwd),
    )
  const lookups = [
    run(f.client, '/one'),
    run(f.client, '/two'),
    run(f.client, '/old'),
    run(f.client, '/new'),
  ]
  await run(other.client, '/old')
  expect(f.calls).toHaveLength(4)
  expect(published).toEqual(['/old'])
  active = false
  release()
  await Promise.all(lookups)
  expect(f.peak()).toBe(4)
  expect(f.calls.some((item) => item.startsWith('/old:'))).toBeFalse()
  expect(f.calls).toHaveLength(3 * hashes.length)
  expect(published.sort()).toEqual(['/new', '/old', '/one', '/two'])
})

test('disconnection while reading prevents both late links and further lookups', async () => {
  let active = true
  const f = daemon(async () => {
    active = false
  })
  let publishes = 0
  await resolveTranscriptCommits(
    f.client,
    '/repo',
    hashes.join(','),
    () => active,
    () => publishes++,
  )
  expect(f.calls.length).toBeLessThanOrEqual(2)
  expect(publishes).toBe(0)
})

test('a slow last hash does not hold back earlier links or mutate their snapshot', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  const f = daemon(async (sha) => {
    if (sha === hashes[2]) await gate
  })
  const snapshots: ReadonlyMap<string, unknown>[] = []
  await resolveTranscriptCommits(
    f.client,
    '/repo',
    hashes.slice(0, 3).join(','),
    () => true,
    (entries) => {
      snapshots.push(entries)
      release()
    },
  )
  expect(snapshots.map((snapshot) => snapshot.size)).toEqual([2, 3])
})
