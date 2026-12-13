import type { MessageAttachment, WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import styles from './attachment-preview.style'
import { ImagePreviewTrigger } from './image-viewer'

type Cache = { images: Map<string, string>; pending: Map<string, Promise<string>>; bytes: number }
const caches = new WeakMap<WakuClient, Cache>()
const maxCacheBytes = 8 * 1024 * 1024

function mimeType(name: string, bytes: string) {
  const extension = name.split('.').at(-1)?.toLowerCase()
  const known = (
    {
      avif: 'image/avif',
      gif: 'image/gif',
      heic: 'image/heic',
      jpeg: 'image/jpeg',
      jpg: 'image/jpeg',
      png: 'image/png',
      svg: 'image/svg+xml',
      webp: 'image/webp',
    } as Record<string, string>
  )[extension ?? '']
  if (known) return known
  if (bytes.startsWith('iVBOR')) return 'image/png'
  if (bytes.startsWith('/9j/')) return 'image/jpeg'
  if (bytes.startsWith('R0lG')) return 'image/gif'
  if (bytes.startsWith('UklGR')) return 'image/webp'
  return 'application/octet-stream'
}

async function loadImage(
  client: WakuClient,
  attachment: MessageAttachment,
  refresh = false,
): Promise<string> {
  const reference = attachment.blob_reference
  if (!reference) throw new Error('No image reference is available.')
  let cache = caches.get(client)
  if (!cache) {
    cache = { images: new Map(), pending: new Map(), bytes: 0 }
    caches.set(client, cache)
  }
  const key = `${reference}\u0000${attachment.path}\u0000${attachment.name}`
  if (refresh) {
    const previous = cache.images.get(key)
    if (previous) {
      cache.bytes -= previous.length
      cache.images.delete(key)
    }
  }
  const cached = cache.images.get(key)
  if (cached) return cached
  const existing = cache.pending.get(key)
  if (existing) return existing
  const current = cache
  const operation = (async () => {
    const command = reference.startsWith('waku-blob:')
      ? { type: 'readBlob' as const, reference }
      : { type: 'readAttachment' as const, reference, path: attachment.path }
    const response = await client.request(command)
    if (response.type !== 'blobData') throw new Error('The image is unavailable.')
    const uri = `data:${mimeType(attachment.name, response.bytes)};base64,${response.bytes}`
    if (uri.length <= maxCacheBytes) {
      while (current.bytes + uri.length > maxCacheBytes && current.images.size) {
        const first = current.images.keys().next().value!
        current.bytes -= current.images.get(first)!.length
        current.images.delete(first)
      }
      current.images.set(key, uri)
      current.bytes += uri.length
    }
    return uri
  })()
  current.pending.set(key, operation)
  void operation
    .finally(() => {
      if (current.pending.get(key) === operation) current.pending.delete(key)
    })
    .catch(() => {})
  return operation
}

export function AttachmentPreview({
  client,
  attachment,
  transcript = false,
  showImageErrors = false,
}: {
  client: WakuClient | null
  attachment: MessageAttachment
  transcript?: boolean
  showImageErrors?: boolean
}) {
  const [source, setSource] = useState<string | null>(null)
  const [failed, setFailed] = useState(false)
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    let active = true
    setSource(null)
    setFailed(false)
    if (client && attachment.is_image && !attachment.is_dir && attachment.blob_reference) {
      void loadImage(client, attachment, attempt > 0)
        .then((uri) => {
          if (active) setSource(uri)
        })
        .catch(() => {
          if (active) setFailed(true)
        })
    }
    return () => {
      active = false
    }
  }, [
    client,
    attachment.path,
    attachment.name,
    attachment.blob_reference,
    attachment.is_image,
    attachment.is_dir,
    attempt,
  ])
  if (source)
    return (
      <ImagePreviewTrigger source={source} name={attachment.name}>
        <img
          className={transcript ? styles.transcriptImage : styles.image}
          src={source}
          alt={attachment.name}
          onError={() => {
            setSource(null)
            setFailed(true)
          }}
        />
      </ImagePreviewTrigger>
    )
  if (showImageErrors && failed)
    return (
      <div role="status">
        Image is unavailable.{' '}
        <button
          type="button"
          className="retry-button"
          onClick={() => setAttempt((value) => value + 1)}
        >
          Retry
        </button>
      </div>
    )
  if (attachment.is_dir)
    return (
      <svg
        width="12"
        height="12"
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeWidth="1"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g transform="translate(1 1.5)">
          <path d="M10,6.85000818 L10,3.35494282 C10,2.33048619 9.16951381,1.5 8.14505718,1.5 L8.03890551,1.5 L6.05,1.5 C5.7101663,1.50333179 5.39190119,1.33384149 5.205,1.05 L4.8,0.45 C4.61503877,0.169139834 4.30129316,0 3.965,0 L1.81759157,0 L1.71665232,0 C0.768571421,0 0,0.768571421 0,1.71665232 L0,6.90140835 C0,7.78428614 0.715713862,8.5 1.59859165,8.5 L1.91421906,8.5 L8.21981383,8.5 L8.35000818,8.5 C9.2612735,8.5 10,7.7612735 10,6.85000818 Z" />
          <path d="M2.5,4 L3.67710485,4 L7.95387436,4 L8.2,4 C9.19411255,4 10,4.80588745 10,5.8 L10,6.16435612" />
        </g>
      </svg>
    )
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z" />
      <path d="M14 2v6h6" />
    </svg>
  )
}
