import { Bundle, FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

export function isPackagedPreview() {
  const resources = Bundle.main.resourcePath
  return Boolean(resources &&
    FileManager.default.fileExistsAtPath(`${resources}/goddard-daemon-profile`))
}

function dataDirectory(fallback: string) {
  const override = ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim()
  if (override) return override
  if (isPackagedPreview()) return null
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  return home ? `${home}/${fallback}` : null
}

export function desktopDirectory() {
  return dataDirectory('Library/Application Support/Goddard')
}

export function daemonSettingsDirectory() {
  return dataDirectory('.goddard')
}
