import { accessSync, chmodSync, constants, copyFileSync, existsSync, statSync } from 'node:fs'
import { basename, join } from 'node:path'

/** Install the daemon's companion executables at the paths it resolves. */
export function bundleExecutables(targetDirectory: string, profile: string, bundle: string) {
  const paths = {
    daemon: join(bundle, 'Contents/MacOS/goddard-daemon'),
    agent: join(bundle, 'Contents/Resources/goddard-agent'),
    host: join(bundle, 'Contents/MacOS/waku-runtime-host'),
    repl: join(bundle, 'Contents/Resources/goddard_js_repl'),
    phonon: join(bundle, 'Contents/MacOS/goddard-phonon'),
  }
  const binaries = Object.values(paths).map((destination) => ({
    source: join(targetDirectory, profile, basename(destination)),
    destination,
  }))
  for (const { source } of binaries) {
    if (!existsSync(source)) throw new Error(`Cargo did not produce ${source}`)
  }
  for (const { source, destination } of binaries) {
    copyFileSync(source, destination)
    chmodSync(destination, 0o755)
  }
  return paths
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
