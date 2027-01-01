type NativeStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> & {
  getAllKeys(): string[]
}

const prefix = 'goddard.desktop.localStorage:'

// One's macOS host supplies One.Storage without the DOM localStorage global.
// Keep the application's key space separate from framework-owned native data.
export function desktopStorage(native: NativeStorage): Storage {
  let snapshot: string[] | undefined
  function keys() {
    if (!snapshot) {
      snapshot = native
        .getAllKeys()
        .filter((key) => key.startsWith(prefix))
        .map((key) => key.slice(prefix.length))
      // A synchronous length/key loop needs one native enumeration. Refresh
      // before the next turn so other windows' changes become visible.
      queueMicrotask(() => {
        snapshot = undefined
      })
    }
    return snapshot
  }

  return {
    get length() {
      return keys().length
    },
    key(index) {
      return keys()[index] ?? null
    },
    getItem(key) {
      return native.getItem(prefix + key)
    },
    setItem(key, value) {
      native.setItem(prefix + key, String(value))
      if (snapshot && !snapshot.includes(key)) snapshot.push(key)
    },
    removeItem(key) {
      native.removeItem(prefix + key)
      const index = snapshot?.indexOf(key) ?? -1
      if (index >= 0) snapshot?.splice(index, 1)
    },
    clear() {
      for (const key of [...keys()]) this.removeItem(key)
    },
  }
}
