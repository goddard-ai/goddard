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
