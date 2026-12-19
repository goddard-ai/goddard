// A panel can unmount while its daemon request still owns the recovery journal.
const operations = new Map<string, Promise<void>>()

export function pendingGitOperation(checkout: string) {
  return operations.get(checkout)
}

export function beginGitOperation(checkout: string) {
  if (operations.has(checkout)) return null
  let finish!: () => void
  const pending = new Promise<void>((resolve) => {
    finish = resolve
  })
  operations.set(checkout, pending)
  return () => {
    if (operations.get(checkout) !== pending) return
    operations.delete(checkout)
    finish()
  }
}
