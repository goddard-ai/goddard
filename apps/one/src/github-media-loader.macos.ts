import { FileHandle, Pipe, Process } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'
import { cacheMediaScript, githubMediaCache, mediaFile } from './github-media-cache'

export const loadGithubMedia = githubMediaCache(async (url) => {
  const root = desktopDirectory()
  if (!root?.startsWith('/')) return null
  const dir = root + '/one-cache/pull-request-media'
  const file = await mediaFile(url)
  const bytes = new TextEncoder().encode('url = "' + url + '"\n')
  return new Promise<string | null>((resolve) => {
    const child = Process.init()
    const input = Pipe.init()
    child.launchPath = '/bin/sh'
    child.arguments = ['-c', cacheMediaScript, 'github-media', dir, file]
    child.environment = { PATH: '/usr/bin:/bin', LC_ALL: 'C' }
    child.standardInput = input
    child.standardOutput = child.standardError = FileHandle.nullDevice
    child.terminationHandler = (process) =>
      resolve(process.terminationStatus === 0 ? dir + '/' + file : null)
    try {
      child.run()
      input.fileHandleForReading.close()
      input.fileHandleForWriting.write(bytes.buffer as ArrayBuffer)
    } finally {
      input.fileHandleForWriting.close()
    }
  })
})
