import { NSPasteboard, NSPasteboard_PasteboardType } from 'one/macos/AppKit'
import { FileManager, NSURL } from 'one/macos/Foundation'
import { MAX_WIRE_MESSAGE_BYTES, type MessageAttachment, type WakuClient } from '@waku/client'
import { importAttachmentBytes } from './attachments'

const maxBytes = Math.min(
  32 * 1024 * 1024,
  Math.floor((MAX_WIRE_MESSAGE_BYTES * 3) / 4) - 1024 * 1024,
)

/** Capture Finder file URLs at paste time, before the clipboard can change. */
export function clipboardFilePaths(): string[] {
  const items = NSPasteboard.general.pasteboardItems ?? []
  if (!items[0]?.types.includes(NSPasteboard_PasteboardType.fileURL)) return []
  return items.flatMap((item) => {
    const raw = item.string(NSPasteboard_PasteboardType.fileURL)
    const url = raw ? NSURL.initString(raw) : null
    return url?.isFileURL && url.path ? [url.path] : []
  })
}

/** Read local Finder files and import their bytes, including for remote daemons. */
export async function importClipboardFiles(
  client: WakuClient,
  paths: string[],
): Promise<MessageAttachment[]> {
  const files = FileManager.default
  const attachments: MessageAttachment[] = []
  for (const path of paths) {
    const name = path.split('/').filter(Boolean).at(-1) || 'attachment'
    const info = files.fileExistsAtPathIsDirectory(path)
    if (!info.$ret) throw new Error(`Could not read ${name}.`)
    if (info.$out.isDirectory) throw new Error(`Folder paste is not available for ${name} yet.`)
    const size = files.attributesOfItem(path).get('size')
    if (typeof size === 'number' && size > maxBytes)
      throw new Error(`${name} is too large to attach.`)
    const data = files.contents(path)
    if (!data) throw new Error(`Could not read ${name}.`)
    attachments.push(await importAttachmentBytes(client, name, undefined, new Uint8Array(data)))
  }
  return attachments
}

/** Text on a mixed clipboard keeps the desktop's normal paste priority. */
export function clipboardHasImageWithoutText(): boolean {
  const board = NSPasteboard.general
  return (
    !board.types?.includes(NSPasteboard_PasteboardType.string) &&
    board.canReadItem(['public.image'])
  )
}
