import { FileAttributeKey, FileManager, NSURL } from 'one/macos/Foundation'
export function writePrivateFile(directory: string, path: string, data: ArrayBuffer, mode: 'replace' | 'create' = 'replace') {
  const files = FileManager.default
  files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(
    directory,
    true,
    new Map([[FileAttributeKey.posixPermissions, 0o700]]),
  )
  const temp = directory + '/.' + crypto.randomUUID() + '.tmp'
  if (!files.createFile(temp, data, new Map([[FileAttributeKey.posixPermissions, 0o600]])))
    throw new Error('Could not write private desktop data.')
  try {
    if (mode === 'replace' && files.fileExistsAtPath(path))
      files.replaceItemAtURL(NSURL.initFileURLWithPath(path), NSURL.initFileURLWithPath(temp))
    else files.moveItemAtPathToPath(temp, path)
  } finally {
    if (files.fileExistsAtPath(temp)) files.removeItemAtPath(temp)
  }
}
