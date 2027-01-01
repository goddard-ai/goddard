import { NSPasteboard, NSPasteboard_PasteboardType } from 'one/macos/AppKit'
import { FileAttributeType, FileManager, NSURL } from 'one/macos/Foundation'
import { MAX_WIRE_MESSAGE_BYTES, type MessageAttachment, type WakuClient } from '@waku/client'
import { copyComposerPastes, pasteComposerPastes } from './composer-clipboard'
import type { ComposerSelection } from './composer-edit-history'
import { importAttachmentBytes } from './attachments'
import { requireAttachmentImport, type AttachmentImportCurrent } from './attachment-import-guard'

const maxBytes = Math.min(
  32 * 1024 * 1024,
  Math.floor((MAX_WIRE_MESSAGE_BYTES * 3) / 4) - 1024 * 1024,
)

async function importClipboardDirectory(
  client: WakuClient,
  root: string,
  name: string,
  current?: AttachmentImportCurrent,
): Promise<MessageAttachment> {
  const files = FileManager.default
  const pending = ['']
  const entries: Array<{ relativePath: string; dataBase64: string }> = []
  let totalBytes = 0
  while (pending.length) {
    requireAttachmentImport(current)
    const relative = pending.pop()!
    const directory = relative ? `${root}/${relative}` : root
    for (const child of files.contentsOfDirectoryAtPath(directory)) {
      requireAttachmentImport(current)
      if (!child || child === '.' || child === '..' || child.includes('/'))
        throw new Error(`Could not read ${name}.`)
      const relativePath = relative ? `${relative}/${child}` : child
      const path = `${root}/${relativePath}`
      const attributes = files.attributesOfItem(path)
      const kind = attributes.get('type')
      if (kind === FileAttributeType.typeSymbolicLink) continue
      if (kind === FileAttributeType.typeDirectory) {
        pending.push(relativePath)
        continue
      }
      if (kind !== FileAttributeType.typeRegular) continue
      if (entries.length >= 4096) throw new Error(`${name} contains too many files.`)
      const size = attributes.get('size')
      if (typeof size === 'number' && totalBytes + size > maxBytes)
        throw new Error(`${name} is too large to attach.`)
      const data = files.contents(path)
      if (!data) throw new Error(`Could not read ${relativePath}.`)
      const bytes = new Uint8Array(data)
      totalBytes += bytes.length
      if (totalBytes > maxBytes) throw new Error(`${name} is too large to attach.`)
      let binary = ''
      for (let index = 0; index < bytes.length; index += 32768)
        binary += String.fromCharCode(...bytes.subarray(index, index + 32768))
      entries.push({ relativePath, dataBase64: btoa(binary) })
    }
  }
  requireAttachmentImport(current)
  const response = await client.request({
    type: 'importAttachment',
    name,
    upload: { kind: 'directory', entries },
  })
  if (response.type !== 'attachmentStored') throw new Error(`Could not import ${name}.`)
  return {
    path: response.attachment.path,
    mention: `${response.attachment.path.replace(/\/$/, '')}/`,
    name: response.attachment.name,
    is_dir: true,
    is_image: false,
    blob_reference: response.attachment.reference,
  }
}

// Use GPUI's two private pasteboard types alongside the public text. Plain
// selections, files and unrelated pasteboard formats stay on One's own path.
export function copyClipboardPastes(selection: ComposerSelection): boolean {
  const { value, start, end, pastes } = selection
  if (!pastes?.length || start === end) return false
  const clip = copyComposerPastes(value, start, end, pastes)
  if (!clip) return false
  const metadata = new TextEncoder().encode(clip.metadata)
  const board = NSPasteboard.general
  board.clearContents()
  return board.setString(clip.fallback, NSPasteboard_PasteboardType.string) &&
    board.setData(clip.checksum, 'zed-text-hash') &&
    board.setData(metadata.buffer, 'zed-metadata')
}

export function readClipboardPastes(text: string, submitWords: string | null) {
  if (!text.includes('> **Pasted text**')) return
  // NSPasteboardItem rejects GPUI's legacy type names as invalid UTIs.
  const board = NSPasteboard.general
  const change = board.changeCount
  if (!board.types?.includes('zed-metadata')) return
  const checksum = board.data('zed-text-hash')
  const metadata = board.data('zed-metadata')
  if (!checksum || !metadata || board.changeCount !== change) return
  return pasteComposerPastes(text, new TextDecoder().decode(metadata), checksum, submitWords)
}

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
  current?: AttachmentImportCurrent,
): Promise<MessageAttachment[]> {
  const files = FileManager.default
  const attachments: MessageAttachment[] = []
  for (const path of paths) {
    requireAttachmentImport(current)
    const name = path.split('/').filter(Boolean).at(-1) || 'attachment'
    const info = files.fileExistsAtPathIsDirectory(path)
    if (!info.$ret) throw new Error(`Could not read ${name}.`)
    const kind = files.attributesOfItem(path).get('type')
    if (kind === FileAttributeType.typeSymbolicLink)
      throw new Error(`Symbolic-link attachments are not supported: ${name}.`)
    if (info.$out.isDirectory) {
      attachments.push(await importClipboardDirectory(client, path, name, current))
      continue
    }
    const size = files.attributesOfItem(path).get('size')
    if (typeof size === 'number' && size > maxBytes)
      throw new Error(`${name} is too large to attach.`)
    const data = files.contents(path)
    if (!data) throw new Error(`Could not read ${name}.`)
    attachments.push(await importAttachmentBytes(client, name, undefined, new Uint8Array(data), current))
  }
  return attachments
}

export function composerClipboard() {
  const board = NSPasteboard.general
  const text = board.string(NSPasteboard_PasteboardType.string) ?? ''
  const paths = clipboardFilePaths()
  const image = !text && !paths.length ? board.data('public.png') : null
  return { text, paths, image }
}
