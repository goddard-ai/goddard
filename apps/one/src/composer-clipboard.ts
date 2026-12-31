import type { InlinePaste } from './composer-inline-pastes'
import { markedPaste } from './composer-paste-submit'
import { utf8Length } from './utf8'

const marker = '\uFFF9'
const markerBytes = utf8Length(marker)
const quote = '\n\n> **Pasted text**\n>\n> '
const block = (text: string) => quote + text.replaceAll('\n', '\n> ') + '\n\n'

type ClipboardPaste = [number, { PastedText: { text: string; category: string | null } }]
type ClipboardContents = { text: string; atoms: ClipboardPaste[] }

// GPUI ClipboardString::text_hash uses the SeaHash 4.1 streaming checksum
// of Rust's Hash for str (UTF-8 followed by 0xff), stored in big-endian order.
export function clipboardChecksum(text: string): ArrayBuffer {
  const bytes = new TextEncoder().encode(text)
  const length = bytes.length + 1
  const padded = new Uint8Array(Math.ceil(length / 8) * 8)
  padded.set(bytes)
  padded[bytes.length] = 255
  const words = new DataView(padded.buffer)
  const lanes = [0x16f11fe89b0d677cn, 0xb480a793d8e6c86cn, 0x6fe2e5aaf078ebc9n, 0x14f994a4c5259381n]
  const diffuse = (value: bigint) => {
    const multiplier = 0x6eed0e9da4d94a4fn
    const product = BigInt.asUintN(64, value * multiplier)
    return BigInt.asUintN(64, (product ^ ((product >> 32n) >> (product >> 60n))) * multiplier)
  }
  for (let i = 0; i < length; i += 8) {
    const lane = (i / 8) % 4
    lanes[lane] = diffuse(lanes[lane] ^ words.getBigUint64(i, true))
  }
  const result = new ArrayBuffer(8)
  new DataView(result).setBigUint64(
    0,
    diffuse(lanes.reduce((sum, lane) => sum ^ lane, BigInt(length))),
  )
  return result
}

// Partial chips remain ordinary selected text. The metadata describes only
// fully selected pastes and contains no draft revisions or task identity.
export function copyComposerPastes(
  value: string,
  start: number,
  end: number,
  pastes: readonly InlinePaste[],
) {
  const atoms: ClipboardPaste[] = []
  let text = '',
    fallback = '',
    cursor = start,
    bytes = 0
  for (const paste of pastes) {
    if (paste.start < start || paste.end > end) continue
    const before = value.slice(cursor, paste.start)
    const payload = value.slice(paste.start, paste.end)
    bytes += utf8Length(before)
    atoms.push([bytes, { PastedText: { text: payload, category: paste.category ?? null } }])
    bytes += markerBytes
    text += before + marker
    fallback += before + block(payload)
    cursor = paste.end
  }
  if (!atoms.length) return
  const tail = value.slice(cursor, end)
  text += tail
  fallback += tail
  if (text.includes('\r') || text.split(marker).length !== atoms.length + 1) return
  return {
    fallback,
    metadata: JSON.stringify({ goddard_chips: 1, fallback, content: { text, atoms } }),
    checksum: clipboardChecksum(fallback),
  }
}

function decodeContents(raw: string, fallback: string): ClipboardContents | undefined {
  let data
  try {
    data = JSON.parse(raw)
  } catch {
    return
  }
  if (data?.goddard_chips !== 1 || data.fallback !== fallback) return
  const content = data.content
  if (
    typeof content?.text !== 'string' ||
    content.text.includes('\r') ||
    !Array.isArray(content.atoms) ||
    !content.atoms.length
  )
    return
  let offset = 0,
    cursor = 0,
    visible = ''
  for (const entry of content.atoms) {
    const index = content.text.indexOf(marker, cursor)
    if (index < 0 || !Array.isArray(entry) || entry.length !== 2) return
    const before = content.text.slice(cursor, index)
    offset += utf8Length(before)
    const paste = entry[1]?.PastedText
    if (
      entry[0] !== offset ||
      typeof paste?.text !== 'string' ||
      !paste.text.trim() ||
      paste.text.includes('\r')
    )
      return
    if (
      paste.category != null &&
      (typeof paste.category !== 'string' || /[\r\n\uFFF9-\uFFFB]/.test(paste.category))
    )
      return
    visible += before + block(paste.text)
    offset += markerBytes
    cursor = index + 1
  }
  // Clipboard metadata comes from outside the app. Require the payloads
  // themselves to reproduce the plain text the user actually copied.
  if (content.text.includes(marker, cursor) || visible + content.text.slice(cursor) !== fallback)
    return
  return content
}

export function pasteComposerPastes(
  fallback: string,
  metadata: string,
  checksum: ArrayBuffer,
  submitWords: string | null,
) {
  if (
    checksum.byteLength !== 8 ||
    new DataView(checksum).getBigUint64(0) !==
      new DataView(clipboardChecksum(fallback)).getBigUint64(0)
  )
    return
  const content = decodeContents(metadata, fallback)
  if (!content) return
  const marked = submitWords === null ? null : markedPaste(content.text, submitWords)
  const parts = (marked ?? content.text).split(marker)
  if (parts.length !== content.atoms.length + 1) return
  let text = parts[0]
  const pastes: InlinePaste[] = []
  for (const [index, [, atom]] of content.atoms.entries()) {
    const { text: payload, category } = atom.PastedText
    const start = text.length
    text += payload
    pastes.push({
      start,
      end: text.length,
      revision: crypto.randomUUID(),
      ...(category && { category }),
    })
    text += parts[index + 1]
  }
  return { text, pastes, submit: marked !== null }
}
