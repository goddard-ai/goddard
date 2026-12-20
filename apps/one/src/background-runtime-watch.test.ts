import { expect, test } from 'bun:test'
import { watchBackgroundRuntimes } from './background-runtime-watch'

test('background checks rotate in bounded batches and retry failed probes', async () => {
  const probed: string[] = []
  const missing: string[] = []
  const watch = watchBackgroundRuntimes({
    intervalMs: 60_000,
    batchSize: 2,
    targets: () => ['e', 'a', 'd', 'c', 'b'],
    probe: async (id) => {
      probed.push(id)
      if (id === 'b') throw new Error('offline')
      return id !== 'c'
    },
    missing: (id) => { missing.push(id) },
  })
  try {
    await watch.check()
    await watch.check()
    await watch.check()
    expect(probed).toEqual(['a', 'b', 'c', 'd', 'e', 'a'])
    expect(missing).toEqual(['c'])
    await watch.check()
    expect(probed.at(-1)).toBe('c')
    expect(probed.filter((id) => id === 'b')).toHaveLength(2)
  } finally {
    watch.stop()
  }
})

test('late probes do not report removed tasks or a retired connection', async () => {
  let targets = ['a']
  let finish!: (present: boolean) => void
  let reports = 0
  const watch = watchBackgroundRuntimes({
    intervalMs: 60_000,
    targets: () => targets,
    probe: () => new Promise((resolve) => { finish = resolve }),
    missing: () => { reports++ },
  })
  const first = watch.check()
  targets = []
  finish(false)
  await first
  targets = ['a']
  const second = watch.check()
  await watch.check()
  watch.stop()
  finish(false)
  await second
  expect(reports).toBe(0)
})
