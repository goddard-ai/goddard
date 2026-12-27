import {
  NSApplication,
  NSApplication_ModalResponse,
  NSSavePanel,
  NSWorkspace,
} from 'one/macos/AppKit'
import { FileHandle, NSURL, Process } from 'one/macos/Foundation'

export function revealWorkspacePath(path: string): void {
  NSWorkspace.shared.activateFileViewerSelecting([NSURL.fileURLWithPath(path)])
}

/** Copy the selected local file after the user chooses a destination. */
export async function saveWorkspacePathAs(
  source: string,
  name: string,
  current: () => boolean = () => true,
): Promise<void> {
  const separator = source.lastIndexOf('/')
  if (separator < 0 || !source.startsWith('/')) throw new Error('The file path is unavailable.')
  const directory = separator === 0 ? '/' : source.slice(0, separator)
  const panel = await NSSavePanel.init()
  await panel.setDirectoryURL(NSURL.fileURLWithPath(directory))
  await panel.setNameFieldStringValue(name)
  const window = await (await NSApplication.shared).keyWindow
  const response = await (window ? panel.beginSheetModal(window) : panel.begin())
  if (response !== (await NSApplication_ModalResponse.OK)) return
  const selected = await panel.url
  const url = selected ? NSURL.initString(selected) : null
  if (!url?.isFileURL || !url.path) throw new Error('The selected destination is unavailable.')
  if (!current()) return
  const scoped = url.startAccessingSecurityScopedResource()
  try {
    const child = Process.init()
    child.launchPath = '/bin/cp'
    child.arguments = ['--', source, url.path]
    child.standardInput = FileHandle.nullDevice
    child.standardOutput = FileHandle.nullDevice
    child.standardError = FileHandle.nullDevice
    await new Promise<void>((resolve, reject) => {
      child.terminationHandler = (process) => {
        if (process.terminationStatus === 0) resolve()
        else reject(new Error('Could not save the file.'))
      }
      try {
        child.run()
      } catch {
        reject(new Error('Could not save the file.'))
      }
    })
  } finally {
    if (scoped) url.stopAccessingSecurityScopedResource()
  }
}
