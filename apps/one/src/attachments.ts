import { MAX_WIRE_MESSAGE_BYTES, type MessageAttachment, type WakuClient } from '@waku/client'
import { One } from 'one'

const maxBytes = Math.min(
  32 * 1024 * 1024,
  Math.floor((MAX_WIRE_MESSAGE_BYTES * 3) / 4) - 1024 * 1024,
)

export async function importAttachmentBytes(
  client: WakuClient,
  name: string,
  mimeType: string | undefined,
  bytes: Uint8Array,
): Promise<MessageAttachment> {
  if (bytes.length > maxBytes) throw new Error(`${name} is too large to attach.`)
  let binary = ''
  for (let index = 0; index < bytes.length; index += 32768)
    binary += String.fromCharCode(...bytes.subarray(index, index + 32768))
  return importEncoded(client, name, mimeType, btoa(binary))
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
      /\.(avif|gif|heic|jpe?g|png|svg|webp)$/i.test(name),
    blob_reference: stored.attachment.reference,
  }
}

export async function importNativeClipboardImage(client: WakuClient): Promise<MessageAttachment[]> {
  const image = await One.Clipboard.getImage({ format: 'png' })
  const match = image?.data.match(/^data:image\/png;base64,([A-Za-z0-9+/=]+)$/)
  if (!match) throw new Error('Could not read the clipboard image.')
  return [await importEncoded(client, 'image.png', 'image/png', match[1]!)]
}

/** Import files from an explicit clipboard paste into the daemon's attachment store. */
export async function importPastedFiles(
  client: WakuClient,
  files: readonly File[],
): Promise<MessageAttachment[]> {
  const attachments: MessageAttachment[] = []
  for (const file of files) {
    const extension = file.type === 'image/jpeg' ? 'jpg' : file.type.split('/')[1] || 'bin'
    const name = file.name || `attachment.${extension.replace(/[^a-z0-9]/gi, '') || 'bin'}`
    if (file.size > maxBytes) throw new Error(`${name} is too large to attach.`)
    attachments.push(
      await importAttachmentBytes(
        client,
        name,
        file.type,
        new Uint8Array(await file.arrayBuffer()),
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
