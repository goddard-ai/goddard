/** Periodically check the selected busy runtime without overlapping requests. */
export function watchRuntimePresence(options: {
  current: () => string | null
  probe: () => Promise<string | null>
  missing: () => void
  replaced: () => void
  intervalMs?: number
}) {
  let stopped = false
  let checking = false
  async function check() {
    const runtime = options.current()
    if (stopped || checking || !runtime) return
    checking = true
    try {
      const found = await options.probe()
      if (stopped || options.current() !== runtime) return
      if (!found) options.missing()
      else if (found !== runtime) options.replaced()
    } catch {
      // A failed probe does not establish that a runtime is missing.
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
