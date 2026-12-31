import { FileAttributeType, FileManager } from 'one/macos/Foundation'
import { daemonSettingsDirectory } from './desktop-directory.macos'
import { writePrivateFile } from './private-file.macos'
import { speechDirectory, type SpeechStorage } from './speech-library'
import type { SpeechEngine } from './speech-gateway'

export async function speechStorage(
  engine: SpeechEngine,
  remote: string | null,
): Promise<SpeechStorage | null> {
  const base = daemonSettingsDirectory()
  if (!base?.startsWith('/')) return null
  const path = await speechDirectory(engine, remote)
  const root = base + '/' + path
  const clips = root + '/clips'
  const index = root + '/index.json'
  const files = FileManager.default
  function checkDirectory() {
    let dir = base!
    for (const part of [...path.split('/'), 'clips']) {
      dir += '/' + part
      if (
        files.fileExistsAtPath(dir) &&
        files.attributesOfItem(dir).get('type') !== FileAttributeType.typeDirectory
      )
        throw Error('Unsafe speech directory')
    }
  }
  function read(file: string, limit: number) {
    if (!files.fileExistsAtPath(file)) return null
    const attrs = files.attributesOfItem(file)
    if (attrs.get('type') !== FileAttributeType.typeRegular || Number(attrs.get('size')) > limit)
      throw Error('Invalid speech file')
    const bytes = files.contents(file)
    if (!bytes) throw Error('Unreadable speech file')
    return bytes
  }
  return {
    index() {
      checkDirectory()
      const data = read(index, 8 * 1024 * 1024)
      return data ? new TextDecoder().decode(data) : null
    },
    save(text) {
      writePrivateFile(root, index, new TextEncoder().encode(text).buffer as ArrayBuffer)
    },
    read(file) {
      checkDirectory()
      return read(clips + '/' + file, 32 * 1024 * 1024)
    },
    create(file, bytes) {
      writePrivateFile(clips, clips + '/' + file, bytes, 'create')
    },
    remove(file) {
      const target = clips + '/' + file
      if (
        files.fileExistsAtPath(target) &&
        files.attributesOfItem(target).get('type') === FileAttributeType.typeRegular
      )
        files.removeItemAtPath(target)
    },
  }
}
