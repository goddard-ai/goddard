import { MAX_WIRE_MESSAGE_BYTES, type MessageAttachment, type WakuClient } from '@waku/client'
import { One } from 'one'

const maxBytes = Math.min(
  32 * 1024 * 1024,
  Math.floor((MAX_WIRE_MESSAGE_BYTES * 3) / 4) - 1024 * 1024,
)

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
    if (bytes.length > maxBytes) throw new Error(`${file.name} is too large to attach.`)
    let binary = ''
    for (let index = 0; index < bytes.length; index += 32768)
      binary += String.fromCharCode(...bytes.subarray(index, index + 32768))
    const stored = await client.request({
      type: 'importAttachment',
      name: file.name,
      upload: { kind: 'file', data_base64: btoa(binary) },
    })
    if (stored.type !== 'attachmentStored') throw new Error(`Could not import ${file.name}.`)
    attachments.push({
      path: stored.attachment.path,
      mention: stored.attachment.path,
      name: stored.attachment.name,
      is_dir: stored.attachment.isDir,
      is_image:
        file.mimeType?.startsWith('image/') === true ||
        /\.(avif|gif|heic|jpe?g|png|svg|webp)$/i.test(file.name),
      blob_reference: stored.attachment.reference,
    })
  }
  return attachments
}
