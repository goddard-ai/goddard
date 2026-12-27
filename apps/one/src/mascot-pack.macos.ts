import { FileManager, FileAttributeType, FileHandle, Process } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'
import { createMascotPack } from './mascot-catalog'

function clone(destination: string) {
  const child = Process.init()
  child.launchPath = '/usr/bin/git'
  child.arguments = [
    'clone',
    '--quiet',
    '--depth',
    '1',
    '--branch',
    'icons/ipaslogo',
    'https://github.com/goddard-ai/goddard',
    destination,
  ]
  child.environment = { PATH: '/usr/bin:/bin', GIT_TERMINAL_PROMPT: '0' }
  child.standardInput = child.standardOutput = child.standardError = FileHandle.nullDevice
  return new Promise<void>((resolve, reject) => {
    child.terminationHandler = (process) => {
      if (process.terminationStatus === 0) resolve()
      else reject(new Error('Mascot pack unavailable'))
    }
    child.run()
  })
}

function localPack(root: string) {
  const files = FileManager.default
  const parent = root + '/avatar-packs'
  const dir = parent + '/ipaslogo'
  const select = createMascotPack({
    installed: () => files.fileExistsAtPath(dir + '/manifest.json'),
    async install() {
      if (files.fileExistsAtPath(dir)) throw new Error('Incomplete mascot pack')
      files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(parent, true)
      const staging = parent + '/.ipaslogo-' + crypto.randomUUID()
      try {
        await clone(staging)
        if (!files.fileExistsAtPath(staging + '/manifest.json'))
          throw new Error('Missing mascot manifest')
        files.moveItemAtPathToPath(staging, dir)
      } finally {
        if (files.fileExistsAtPath(staging)) files.removeItemAtPath(staging)
      }
    },
    files: () => files.contentsOfDirectoryAtPath(dir + '/webp'),
  })
  return async (seed: string) => {
    const name = await select(seed)
    const path = dir + '/webp/' + name
    if (files.attributesOfItem(path).get('type') !== FileAttributeType.typeRegular) return null
    return path
  }
}

let pack: ReturnType<typeof localPack> | undefined
export async function mascotSource(seed: string) {
  if (!pack) {
    const directory = desktopDirectory()
    if (!directory) return null
    pack = localPack(directory)
  }
  return pack(seed)
}
