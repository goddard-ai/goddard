import { NSApplication, NSApplication_ModalResponse, NSOpenPanel } from 'one/macos/AppKit'
import { NSURL } from 'one/macos/Foundation'
import type { MessageAttachment, WakuClient } from '@waku/client'
import { importClipboardFiles } from './clipboard.macos'
import { requireAttachmentImport, type AttachmentImportCurrent } from './attachment-import-guard'

/** Select local files or folders and import them into the task daemon. */
export async function pickMacAttachments(client: WakuClient, current?: AttachmentImportCurrent): Promise<MessageAttachment[]> {
  const panel = await NSOpenPanel.init()
  await panel.setCanChooseFiles(true)
  await panel.setCanChooseDirectories(true)
  await panel.setAllowsMultipleSelection(true)
  const window = await (await NSApplication.shared).keyWindow
  const okay = await NSApplication_ModalResponse.OK
  const response = await (window ? panel.beginSheetModal(window) : panel.begin())
  if (response !== okay) return []
  requireAttachmentImport(current)
  const attachments: MessageAttachment[] = []
  for (const uri of await panel.urls) {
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
