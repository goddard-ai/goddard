import { execFileSync } from 'node:child_process'
import { accessSync, constants, existsSync, lstatSync } from 'node:fs'
import { join } from 'node:path'

const helper = 'Helpers/One Computer Use.app/Contents'
export const previewSwiftLibrary = 'Frameworks/OneSwiftPackages.dylib'
export const previewDriver = helper + '/Frameworks/libcua_driver_sdk.dylib'

function checkEntryPoint(contents: string, name: string) {
  const executable = execFileSync(
    '/usr/bin/plutil',
    ['-extract', 'CFBundleExecutable', 'raw', '-o', '-', join(contents, 'Info.plist')],
    { encoding: 'utf8' },
  ).trimEnd()
  if (executable !== name)
    throw new Error(`Expected CFBundleExecutable to be ${name} in ${contents}`)
}

// A valid signature and architecture alone do not make a relocated binary runnable.
export function previewExecutables(app: string) {
  const contents = join(app, 'Contents')
  checkEntryPoint(contents, 'One')
  checkEntryPoint(join(contents, helper), 'One Computer Use')
  const programs = [
    'MacOS/One',
    'MacOS/goddard-daemon',
    'MacOS/waku-runtime-host',
    'MacOS/goddard-phonon',
    'Resources/goddard-agent',
    'Resources/goddard_js_repl',
    helper + '/MacOS/One Computer Use',
  ]
  const sandbox = 'Resources/shuru'
  if (existsSync(join(contents, sandbox))) programs.push(sandbox)
  for (const program of programs) {
    const path = join(contents, program)
    const file = lstatSync(path)
    if (!file.isFile() || !(file.mode & 0o100))
      throw new Error(`Expected a runnable file at ${program}`)
    accessSync(path, constants.X_OK)
  }
  return programs
}

// Check the load command for the slice we will actually run. The SDK and
// linker versions in the same output can be newer than the deployment target.
export function checkMacOSMinimum(executable: string, build: string, declared: string) {
  const minimum = /^\s*minos\s+(\d+\.\d+(?:\.\d+)?)\s*$/m.exec(build)?.[1]
  if (!minimum || !/^\s*platform\s+MACOS\s*$/m.test(build))
    throw new Error(`Missing macOS deployment target for ${executable}.`)
  if (!/^\d+\.\d+(?:\.\d+)?$/.test(declared))
    throw new Error('Invalid LSMinimumSystemVersion in the preview.')
  // A missing patch means zero here. Bun otherwise accepts it as a wildcard.
  const version = (value: string) => (value.split('.').length === 2 ? value + '.0' : value)
  if (Bun.semver.order(version(minimum), version(declared)) > 0)
    throw new Error(
      `${executable} requires macOS ${minimum}, but the preview declares ${declared}.`,
    )
  // A toolchain upgrade can raise the plist and every binary together.
  // Keep the oldest system promised in the preview installation instructions.
  if (Bun.semver.order(version(declared), '26.0.0') > 0)
    throw new Error(`The preview declares macOS ${declared} and must still run on macOS 26.0.`)
}
