import type { WakuClient } from '@waku/client'
import { gitRoot, type GitFileTarget } from './git-file-content'

const formats = new Map(
  Object.entries({
    png: 'png',
    jpg: 'jpeg',
    jpeg: 'jpeg',
    webp: 'webp',
    gif: 'gif',
    svg: 'svg+xml',
    bmp: 'bmp',
    tif: 'tiff',
    tiff: 'tiff',
    ico: 'x-icon',
    pnm: 'x-portable-anymap',
    pbm: 'x-portable-bitmap',
    pgm: 'x-portable-graymap',
    ppm: 'x-portable-pixmap',
  }),
)

export function fileImageType(target: GitFileTarget) {
  // The daemon's binary operation reads the live checkout, never a Git ref.
  if (target.source !== 'worktree') return null
  const name = target.path.split(/[\\/]/).pop() ?? ''
  const dot = name.lastIndexOf('.')
  if (dot <= 0) return null
  return formats.get(name.slice(dot + 1).toLowerCase()) ?? null
}

export async function readFileImage(client: WakuClient, cwd: string, target: GitFileTarget) {
  const type = fileImageType(target)
  if (!type || (target.root !== undefined && target.root !== cwd))
    throw new Error('The image is not part of this workspace.')
  const root = target.root ?? (await gitRoot(client, cwd))
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'readBinaryFile', root, relative_path: target.path },
  })
  if (response.type !== 'workspace' || response.result.type !== 'file' || !response.result.data)
    throw new Error('Could not read the image.')
  return { root, source: 'data:image/' + type + ';base64,' + response.result.data }
}

export type FileImageResult = { root: string; source: string } | { error: string }

/** The connection subscription immediately supplies the current state. */
export function watchFileImage(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  publish: (result: FileImageResult) => void,
) {
  let generation = 0
  const unsubscribe = client.subscribeConnectionState((status) => {
    const request = ++generation
    if (status !== 'connected') return
    void readFileImage(client, cwd, target).then(
      (file) => {
        if (request === generation) publish(file)
      },
      (cause) => {
        if (request === generation)
          publish({ error: cause instanceof Error ? cause.message : String(cause) })
      },
    )
  })
  return () => {
    generation++
    unsubscribe()
  }
}

export type Size = { width: number; height: number }
export type ImageView = { zoom: number; pan: number }

export function fitImage(image: Size, viewport: Size): ImageView {
  return { zoom: Math.min(1, viewport.width / image.width, viewport.height / image.height), pan: 0 }
}

export function imageBounds(image: Size, viewport: Size, view: ImageView) {
  const width = image.width * view.zoom
  const height = image.height * view.zoom
  const gap = viewport.height - height
  return {
    width,
    height,
    left: (viewport.width - width) / 2,
    top: gap >= 0 ? gap / 2 : Math.max(gap, Math.min(0, view.pan)),
  }
}

// Match the Rust FileEditorPane. Horizontal centering is independent of zoom.
export function scrollImage(
  image: Size,
  viewport: Size,
  view: ImageView,
  delta: number,
  cursorY: number,
  zooming: boolean,
): ImageView {
  const { top, height } = imageBounds(image, viewport, view)
  if (!zooming && height <= viewport.height) return view
  const factor = delta > 0 ? 1 + delta * 0.01 : 1 / (1 - delta * 0.01)
  const zoom = zooming ? Math.max(0.05, Math.min(32, view.zoom * factor)) : view.zoom
  const pan = zooming ? cursorY - (cursorY - top) * (zoom / view.zoom) : top + delta
  return { zoom, pan: Math.min(0, Math.max(viewport.height - image.height * zoom, pan)) }
}
