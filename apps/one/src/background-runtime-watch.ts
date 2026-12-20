/** Check a bounded rotating batch of busy tasks on one daemon connection. */
export function watchBackgroundRuntimes(options: {
  targets: () => string[]
  probe: (id: string) => Promise<boolean>
  missing: (id: string) => void
  intervalMs?: number
  batchSize?: number
}) {
  let stopped = false
  let checking = false
  let last = ''

  async function check() {
    if (stopped || checking) return
    checking = true
    try {
      const targets = [...new Set(options.targets())].sort()
      if (!targets.length) return
      const start = targets.findIndex((id) => id > last)
      const offset = start < 0 ? 0 : start
      const count = Math.min(options.batchSize ?? 4, targets.length)
      for (let index = 0; index < count && !stopped; index++) {
        const id = targets[(offset + index) % targets.length]!
        last = id
        if (!options.targets().includes(id)) continue
        try {
          const present = await options.probe(id)
          if (!stopped && !present && options.targets().includes(id)) options.missing(id)
        } catch {
          // A failed attachment query does not prove the runtime is absent.
        }
      }
    } finally {
      checking = false
    }
  }
  const timer = setInterval(() => void check(), options.intervalMs ?? 15_000)
  return {
    check,
    stop() {
      stopped = true
      clearInterval(timer)
    },
  }
}
