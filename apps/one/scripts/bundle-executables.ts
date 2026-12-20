import { accessSync, chmodSync, constants, copyFileSync, existsSync, statSync } from 'node:fs'
import { join } from 'node:path'

/** Install the daemon's companion executables at the paths it resolves. */
export function bundleExecutables(targetDirectory: string, profile: string, bundle: string) {
  const binaries = [
    { name: 'goddard-daemon', destination: join(bundle, 'Contents/MacOS/goddard-daemon') },
    { name: 'goddard-agent', destination: join(bundle, 'Contents/Resources/goddard-agent') },
    { name: 'waku-runtime-host', destination: join(bundle, 'Contents/MacOS/waku-runtime-host') },
  ]
  for (const binary of binaries) {
    if (!existsSync(join(targetDirectory, profile, binary.name)))
      throw new Error(`Cargo did not produce ${join(targetDirectory, profile, binary.name)}`)
  }
  for (const binary of binaries) {
    copyFileSync(join(targetDirectory, profile, binary.name), binary.destination)
    chmodSync(binary.destination, 0o755)
  }
  return [binaries[0]!.destination, binaries[1]!.destination, binaries[2]!.destination] as const
}

/** Match the desktop release bundle's optional sandbox runner location. */
export function bundleSandboxRunner(source: string, bundle: string): string | null {
  try {
    accessSync(source, constants.X_OK)
    if (!statSync(source).isFile()) return null
  } catch {
    return null
  }
  const destination = join(bundle, 'Contents/Resources/shuru')
  copyFileSync(source, destination)
  chmodSync(destination, 0o755)
  return destination
}
