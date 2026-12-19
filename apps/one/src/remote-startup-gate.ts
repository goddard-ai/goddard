type Lease = { stop(): void | Promise<void> }

/** Serialize shell mounts so an old remote transport closes before its replacement starts. */
export function createRemoteStartupGate() {
  let previous = Promise.resolve()
  return {
    mount(start: () => Promise<Lease>, onError: () => void) {
      let cancelled = false
      let release!: () => void
      let reject!: (error: unknown) => void
      const finished = new Promise<void>((resolve, fail) => {
        release = resolve
        reject = fail
      })
      void finished.catch(() => {})
      const ready = previous.then(async () => {
        if (cancelled) return null
        return await start()
      })
      void ready.catch(onError)
      previous = finished
      let stopping = false
      return () => {
        if (stopping) return
        stopping = true
        cancelled = true
        const stopped = ready.then(async (lease) => {
          await lease?.stop()
        })
        void stopped.then(release, reject)
      }
    },
  }
}
