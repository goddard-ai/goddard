/** A restore or prompt can arrive while a background archive is awaiting the daemon. */
const users = new Map<string, number>()
const retiring = new Map<string, Promise<void>>()

export function workspaceInUse(id: string) {
  return users.has(id) || retiring.has(id)
}

export async function withWorkspaceUse<T>(id: string, operation: () => Promise<T>) {
  users.set(id, (users.get(id) ?? 0) + 1)
  try {
    const removal = retiring.get(id)
    if (removal) await removal
    return await operation()
  } finally {
    const remaining = users.get(id)! - 1
    if (remaining) users.set(id, remaining)
    else users.delete(id)
  }
}

/** Reserve all sibling task IDs synchronously before the final filesystem request. */
export async function retireWorkspace(ids: string[], operation: () => Promise<void>) {
  if (ids.some(workspaceInUse)) return false
  const removal = Promise.resolve().then(operation)
  for (const id of ids) retiring.set(id, removal)
  try {
    await removal
    return true
  } finally {
    for (const id of ids) retiring.delete(id)
  }
}
