import { execFileSync } from 'node:child_process'
import { accessSync, constants, existsSync, lstatSync, realpathSync } from 'node:fs'
import { basename, dirname, join, normalize } from 'node:path'

const helper = 'Helpers/One Computer Use.app/Contents'
export const previewSwiftLibrary = 'Frameworks/OneSwiftPackages.dylib'
export const previewDriver = helper + '/Frameworks/libcua_driver_sdk.dylib'

export const previewBundleId = 'dev.one.app.goddard'
const previewIdentifiers: Record<string, string> = {
  'MacOS/One': previewBundleId,
  'MacOS/goddard-daemon': 'ai.goddard.desktop.daemon',
  'MacOS/waku-runtime-host': 'ai.goddard.desktop.runtime-host',
  'MacOS/goddard-phonon': 'ai.goddard.desktop.phonon',
  'Resources/goddard-agent': 'ai.goddard.desktop.agent',
  'Resources/goddard_js_repl': 'ai.goddard.desktop.js-repl',
  [helper + '/MacOS/One Computer Use']: previewBundleId + '.computer-use',
}

const pluginIdentifiers: Record<string, string> = {
  'PlugIns/ComposerTextView.bundle/Contents/MacOS/ComposerTextView':
    'ai.goddard.desktop.composertextview',
  'PlugIns/Trackpad.bundle/Contents/MacOS/Trackpad': 'ai.goddard.desktop.trackpad',
  'PlugIns/VoiceConsent.bundle/Contents/MacOS/VoiceConsent': 'ai.goddard.desktop.voiceconsent',
}
export const previewPlugins = Object.keys(pluginIdentifiers)

// Require the right signed program at each path before running any archive code.
// Optional shuru keeps its upstream signature in ad hoc builds.
export function previewSignatureRequirement(program: string, distribution = false) {
  if (distribution && program === 'Resources/shuru') return 'identifier "ai.goddard.desktop.shuru"'
  const identifier = previewIdentifiers[program] ?? pluginIdentifiers[program]
  return identifier ? `identifier "${identifier}"` : undefined
}

// Resolve the staging parent once so macOS aliases such as /var are fine,
// but a linked directory inside the app cannot supply a build-machine file.
function bundleContents(app: string) {
  return join(realpathSync(dirname(app)), basename(app), 'Contents')
}

function bundledFile(contents: string, relative: string, runnable = false) {
  const path = join(contents, relative)
  const file = lstatSync(path)
  if (!file.isFile() || realpathSync(path) !== path)
    throw new Error('Expected a self-contained file at ' + relative)
  if (runnable && !(file.mode & 0o100)) throw new Error('Expected a runnable file at ' + relative)
  accessSync(path, runnable ? constants.R_OK | constants.X_OK : constants.R_OK)
  return path
}

function checkEntryPoint(contents: string, directory: string, name: string, identifier?: string) {
  const plist = bundledFile(contents, join(directory, 'Info.plist'))
  const metadata = JSON.parse(
    execFileSync('/usr/bin/plutil', ['-convert', 'json', '-o', '-', plist], { encoding: 'utf8' }),
  )
  if (metadata.CFBundleExecutable !== name)
    throw new Error(`Expected CFBundleExecutable to be ${name} in ${plist}`)
  if (identifier && metadata.CFBundleIdentifier !== identifier)
    throw new Error(`Expected CFBundleIdentifier to be ${identifier} in ${plist}`)
}

// NSBundle loads the entry named by each plug-in's plist. Verify that it
// selects the same file that the architecture and signature checks inspect.
export function previewNativeModules(app: string) {
  const contents = bundleContents(app)
  const modules = [previewDriver, previewSwiftLibrary, ...previewPlugins]
  for (const file of modules) bundledFile(contents, file)
  for (const plugin of previewPlugins)
    checkEntryPoint(contents, dirname(dirname(plugin)), basename(plugin), pluginIdentifiers[plugin])
  return modules
}

// A valid signature and architecture alone do not make a relocated binary runnable.
export function previewExecutables(app: string) {
  const contents = bundleContents(app)
  checkEntryPoint(contents, '', 'One')
  checkEntryPoint(contents, helper, 'One Computer Use')
  const programs = Object.keys(previewIdentifiers)
  const sandbox = 'Resources/shuru'
  if (existsSync(join(contents, sandbox))) programs.push(sandbox)
  for (const program of programs) bundledFile(contents, program, true)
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

// A build-machine library can make a signed archive work locally but fail
// before startup on another Mac. Resolve paths relative to the relocated
// Contents directory, including the nested Computer Use app's own executable.
export function checkPreviewLibraries(executable: string, commands: string) {
  const loader = dirname(executable)
  const main = executable.startsWith(helper + '/') ? helper + '/MacOS' : 'MacOS'
  const system = (path: string) => /^\/(usr\/lib|System\/Library)\//.test(normalize(path))
  function local(path: string) {
    const match = /^@(loader_path|executable_path)(?:\/(.*))?$/.exec(path)
    if (!match) return null
    const relative = join(match[1] === 'loader_path' ? loader : main, match[2] ?? '')
    return relative === '..' || relative.startsWith('../') ? null : relative
  }
  const roots: string[] = []
  const links: string[] = []
  for (const block of commands.split(/^Load command \d+$/m)) {
    const cmd = /^\s*cmd (LC_\w+)/m.exec(block)?.[1]
    if (
      !cmd ||
      ![
        'LC_RPATH',
        'LC_LOAD_DYLIB',
        'LC_LOAD_WEAK_DYLIB',
        'LC_REEXPORT_DYLIB',
        'LC_LOAD_UPWARD_DYLIB',
        'LC_LAZY_LOAD_DYLIB',
      ].includes(cmd)
    )
      continue
    const path = /^\s*(?:name|path) (.+) \(offset \d+\)/m.exec(block)?.[1]
    if (!path) throw Error('Unreadable library command in ' + executable)
    if (cmd === 'LC_RPATH') {
      if (system(path)) continue
      const root = local(path)
      if (!root) throw Error('Non-portable library search path in ' + executable + ': ' + path)
      roots.push(root)
    } else links.push(path)
  }
  if (!links.length) throw Error('Missing library commands for ' + executable)
  const bundled = new Set([previewDriver, previewSwiftLibrary])
  for (const path of links) {
    if (system(path)) continue
    const candidates = path.startsWith('@rpath/')
      ? roots.map((root) => join(root, path.slice(7)))
      : [local(path)]
    if (!candidates.some((candidate) => candidate && bundled.has(candidate)))
      throw Error('Unresolved library in ' + executable + ': ' + path)
  }
}
