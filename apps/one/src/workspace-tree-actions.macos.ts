import { NSWorkspace } from 'one/macos/AppKit'
import { NSURL } from 'one/macos/Foundation'

export function revealWorkspacePath(path: string): void {
  NSWorkspace.shared.activateFileViewerSelecting([NSURL.fileURLWithPath(path)])
}
