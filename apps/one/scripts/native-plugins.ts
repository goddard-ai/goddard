import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

// Keep this AppKit adapter independent of the Swift compiler used to build One.
export function buildTrackpad(directory: string, signingFlags: string[]) {
  return buildPlugin(directory, signingFlags, 'Trackpad', ['AppKit'])
}

export function buildComposerEditor(directory: string, signingFlags: string[]) {
  return buildPlugin(directory, signingFlags, 'ComposerTextView', ['AppKit'], ['file.svg'])
}

export function buildVoiceConsent(directory: string, signingFlags: string[]) {
  return buildPlugin(directory, signingFlags, 'VoiceConsent', [
    'AVFoundation',
    'AudioToolbox',
    'CoreAudio',
    'Speech',
    'Foundation',
  ])
}

function buildPlugin(
  directory: string,
  signingFlags: string[],
  name: string,
  frameworks: string[],
  icons: string[] = [],
) {
  const bundle = join(directory, name + '.bundle')
  const contents = join(bundle, 'Contents')
  mkdirSync(join(contents, 'MacOS'), { recursive: true })
  for (const icon of icons) {
    mkdirSync(join(contents, 'Resources'), { recursive: true })
    copyFileSync(fileURLToPath(new URL('../../../assets/icons/' + icon, import.meta.url)), join(contents, 'Resources', icon))
  }
  writeFileSync(
    join(contents, 'Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>${name}</string>
  <key>CFBundleIdentifier</key><string>ai.goddard.desktop.${name.toLowerCase()}</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
  <key>CFBundleVersion</key><string>1</string>
</dict></plist>`,
  )
  execFileSync('/usr/bin/xcrun', [
    'clang',
    '-arch',
    'arm64',
    '-mmacosx-version-min=26.0',
    '-fobjc-arc',
    '-bundle',
    ...frameworks.flatMap((framework) => ['-framework', framework]),
    fileURLToPath(new URL('../native/' + name + '.m', import.meta.url)),
    '-o',
    join(contents, 'MacOS', name),
  ])
  execFileSync('/usr/bin/codesign', [...signingFlags, bundle])
  execFileSync('/usr/bin/codesign', ['--verify', '--strict', bundle])
  return bundle
}
