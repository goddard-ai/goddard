import { MAX_WIRE_MESSAGE_BYTES, type MessageAttachment, type WakuClient } from '@waku/client'
import { One } from 'one'
import { requireAttachmentImport, type AttachmentImportCurrent } from './attachment-import-guard'

const maxBytes = Math.min(
  32 * 1024 * 1024,
  Math.floor((MAX_WIRE_MESSAGE_BYTES * 3) / 4) - 1024 * 1024,
)

const imageMimeTypes: Readonly<Record<string, string>> = {
  avif: 'image/avif',
  bmp: 'image/bmp',
  gif: 'image/gif',
  heic: 'image/heic',
  ico: 'image/x-icon',
  jpeg: 'image/jpeg',
  jpg: 'image/jpeg',
  png: 'image/png',
  svg: 'image/svg+xml',
  tif: 'image/tiff',
  tiff: 'image/tiff',
  webp: 'image/webp',
}

export function attachmentImageMimeType(name: string): string | undefined {
  const extension = name.match(/\.([a-z0-9]+)$/i)?.[1]?.toLowerCase()
  return extension && Object.hasOwn(imageMimeTypes, extension) ? imageMimeTypes[extension] : undefined
}

function encodeBytes(bytes: Uint8Array): string {
  let binary = ''
  for (let index = 0; index < bytes.length; index += 32768)
    binary += String.fromCharCode(...bytes.subarray(index, index + 32768))
  return btoa(binary)
}

export async function readPastedText(client: WakuClient, attachment: MessageAttachment) {
  const reference = attachment.blob_reference
  if (!reference) throw new Error('Pasted text is unavailable.')
  const result = await client.request(
    reference.startsWith('waku-blob:')
      ? { type: 'readBlob', reference }
      : { type: 'readAttachment', reference, path: attachment.path },
  )
  if (result.type !== 'blobData') throw new Error('Pasted text is unavailable.')
  const binary = atob(result.bytes)
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index)
  return new TextDecoder().decode(bytes)
}

export async function importPastedText(
  client: WakuClient, text: string, bytes: Uint8Array, current: AttachmentImportCurrent,
): Promise<MessageAttachment> {
  requireAttachmentImport(current)
  if (bytes.length > maxBytes) throw new Error('Pasted text is too large to attach.')
  const preview = Array.from(text.trim().slice(0, 402))
  const stored = await client.request({
    type: 'storeBlob',
    mimeType: 'text/plain',
    bytes: encodeBytes(bytes),
  })
  if (stored.type !== 'blobStored') throw new Error('Could not attach pasted text.')
  return {
    path: stored.path,
    mention: stored.path,
    name: 'paste.txt',
    is_dir: false,
    is_image: false,
    blob_reference: stored.reference,
    pasted_text_preview: preview.slice(0, 200).join('') + (preview.length > 200 ? '…' : ''),
  }
}

export async function importAttachmentBytes(
  client: WakuClient,
  name: string,
  mimeType: string | undefined,
  bytes: Uint8Array,
  current?: AttachmentImportCurrent,
): Promise<MessageAttachment> {
  requireAttachmentImport(current)
  if (bytes.length > maxBytes) throw new Error(`${name} is too large to attach.`)
  const data = encodeBytes(bytes)
  requireAttachmentImport(current)
  return importEncoded(client, name, mimeType, data)
}

async function importEncoded(
  client: WakuClient,
  name: string,
  mimeType: string | undefined,
  data: string,
): Promise<MessageAttachment> {
  if (Math.floor((data.length * 3) / 4) > maxBytes)
    throw new Error(`${name} is too large to attach.`)
  const stored = await client.request({
    type: 'importAttachment',
    name,
    upload: { kind: 'file', data_base64: data },
  })
  if (stored.type !== 'attachmentStored') throw new Error(`Could not import ${name}.`)
  return {
    path: stored.attachment.path,
    mention: stored.attachment.path,
    name: stored.attachment.name,
    is_dir: stored.attachment.isDir,
    is_image:
      mimeType?.startsWith('image/') === true ||
      attachmentImageMimeType(name) !== undefined,
    blob_reference: stored.attachment.reference,
  }
}

/** Import files from an explicit clipboard paste into the daemon's attachment store. */
export async function importPastedFiles(
  client: WakuClient,
  files: readonly File[],
  current?: AttachmentImportCurrent,
): Promise<MessageAttachment[]> {
  const attachments: MessageAttachment[] = []
  for (const file of files) {
    requireAttachmentImport(current)
    const extension = file.type === 'image/jpeg' ? 'jpg' : file.type.split('/')[1] || 'bin'
    const name = file.name || `attachment.${extension.replace(/[^a-z0-9]/gi, '') || 'bin'}`
    if (file.size > maxBytes) throw new Error(`${name} is too large to attach.`)
    attachments.push(
      await importAttachmentBytes(
        client,
        name,
        file.type,
        new Uint8Array(await file.arrayBuffer()),
        current,
      ),
    )
  }
  return attachments
}

/** Pick local files and import their bytes on the daemon host. */
export async function pickAttachments(client: WakuClient): Promise<MessageAttachment[]> {
  const picked = await One.DocumentPicker.getDocument({ multiple: true })
  if (picked.canceled) return []
  const attachments: MessageAttachment[] = []
  for (const file of picked.assets) {
    if (file.size != null && file.size > maxBytes)
      throw new Error(`${file.name} is too large to attach.`)
    const response = await fetch(file.uri)
    if (!response.ok) throw new Error(`Could not read ${file.name}.`)
    const bytes = new Uint8Array(await response.arrayBuffer())
    attachments.push(await importAttachmentBytes(client, file.name, file.mimeType, bytes))
  }
  return attachments
}
