import { Bundle, FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

import { previewDirectory } from './preview-directory'

function resolveDirectory(path: string) {
  const parts = path.split('/').filter((part) => part && part !== '.')
  const suffix: string[] = []
  while (parts.length && !FileManager.default.fileExistsAtPath('/' + parts.join('/'))) {
    suffix.unshift(parts.pop()!)
  }
  const url = NSURL.initFileURLWithPath('/' + parts.join('/')).resolvingSymlinksInPath
  const root = url && NSURL.initString(url)?.path
  return root ? [root, ...suffix].join('/').replace(/^\/+/, '/') : null
}

export function isPackagedPreview() {
  const resources = Bundle.main.resourcePath
  return Boolean(
    resources && FileManager.default.fileExistsAtPath(`${resources}/goddard-daemon-profile`),
  )
}

function dataDirectory(fallback: string) {
  const override = ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim()
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  if (isPackagedPreview()) return previewDirectory(override, home, resolveDirectory)
  if (override) return override
  return home ? `${home}/${fallback}` : null
}

export function desktopDirectory() {
  return dataDirectory('Library/Application Support/Goddard')
}

export function daemonSettingsDirectory() {
  return dataDirectory('.goddard')
}
