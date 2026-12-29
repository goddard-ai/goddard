import { join, resolve } from 'node:path'

export function daemonBuildProfile(args: readonly string[]) {
  if (args.length === 0) return { directory: 'debug', cargoArgs: [] }
  if (args.length === 1 && args[0] === '--release')
    return { directory: 'release', cargoArgs: ['--release'] }
  throw new Error('Expected at most one --release flag for the daemon build profile.')
}

/** Both the One builder and archive verifier must use the same bundle root. */
export function previewBuildOptions(args: readonly string[], appDirectory: string) {
  const flags = [...args]
  const index = flags.indexOf('--outdir')
  let output = join(appDirectory, '.one/native')
  if (index !== -1) {
    const value = flags[index + 1]
    if (!value || value.startsWith('-')) throw new Error('Expected a directory after --outdir.')
    output = resolve(value)
    flags.splice(index, 2)
  }
  const profile = daemonBuildProfile(flags)
  const bundle = join(output, 'macos', 'Goddard.app')
  return { profile, bundle, oneArgs: index === -1 ? [] : ['--outdir', output] }
}
