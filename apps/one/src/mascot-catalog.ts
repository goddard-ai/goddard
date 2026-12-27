import { mascotFile } from './sender-avatar'

export type PackHost = {
  installed: () => boolean
  install: () => Promise<void>
  files: () => string[]
}

export function createMascotPack(host: PackHost) {
  async function load() {
    if (!host.installed()) {
      try {
        await host.install()
      } catch (error) {
        // The desktop may have completed the same install first.
        if (!host.installed()) throw error
      }
    }
    if (!host.installed()) throw new Error('Mascot pack missing')
    const names = host
      .files()
      .filter((name) => name.endsWith('.webp') && !name.includes('/'))
      .sort()
    if (!names.length) throw new Error('No mascots available')
    return names
  }
  let catalog: Promise<string[]> | undefined
  return async (seed: string) => {
    catalog ??= load().catch((error) => {
      catalog = undefined
      throw error
    })
    return mascotFile(seed, await catalog)
  }
}
