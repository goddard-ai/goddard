import { NSApplication, NSApplication_ModalResponse, NSOpenPanel } from 'one/macos/AppKit'
import { FileManager, NSURL } from 'one/macos/Foundation'
import type { MessageAttachment, WakuClient } from '@waku/client'
import { importClipboardFiles } from './clipboard.macos'
import { requireAttachmentImport, type AttachmentImportCurrent } from './attachment-import-guard'

/** Select local files or folders and import them into the task daemon. */
export async function pickMacAttachments(
  client: WakuClient,
  current?: AttachmentImportCurrent,
): Promise<MessageAttachment[]> {
  const selected = await chooseMacPaths(true)
  if (!selected.length) return []
  requireAttachmentImport(current)
  const attachments: MessageAttachment[] = []
  for (const uri of selected) {
    requireAttachmentImport(current)
    const url = NSURL.initString(uri)
    if (!url?.isFileURL || !url.path) throw new Error('The selected file could not be read.')
    const scoped = url.startAccessingSecurityScopedResource()
    try {
      attachments.push(...(await importClipboardFiles(client, [url.path], current)))
    } finally {
      if (scoped) url.stopAccessingSecurityScopedResource()
    }
  }
  return attachments
}

async function chooseMacPaths(multiple: boolean) {
  const panel = await NSOpenPanel.init()
  await panel.setCanChooseFiles(true)
  await panel.setCanChooseDirectories(true)
  await panel.setAllowsMultipleSelection(multiple)
  const window = await (await NSApplication.shared).keyWindow
  const okay = await NSApplication_ModalResponse.OK
  const response = await (window ? panel.beginSheetModal(window) : panel.begin())
  return response === okay ? await panel.urls : []
}

// The local daemon reads this path directly. Do not stage it as a chat attachment.
export async function pickFriendFile() {
  const [uri] = await chooseMacPaths(false)
  if (!uri) return null
  const url = NSURL.initString(uri)
  if (!url?.isFileURL || !url.path) throw new Error('The selected file could not be read.')
  const scoped = url.startAccessingSecurityScopedResource()
  try {
    const info = FileManager.default.fileExistsAtPathIsDirectory(url.path)
    if (!info.$ret) throw new Error('The selected file is unavailable.')
    return { path: url.path, directory: !!info.$out.isDirectory }
  } finally {
    if (scoped) url.stopAccessingSecurityScopedResource()
  }
}
