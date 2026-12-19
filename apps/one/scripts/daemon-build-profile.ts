export function daemonBuildProfile(args: readonly string[]) {
  if (args.length === 0) return { directory: 'debug', cargoArgs: [] }
  if (args.length === 1 && args[0] === '--release')
    return { directory: 'release', cargoArgs: ['--release'] }
  throw new Error('The One macOS build accepts only the optional --release flag.')
}
