import { useContext, useEffect, useMemo, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { NSWorkspace } from 'one/macos/AppKit'
import { DesktopLanguage, desktopText } from './desktop-language'
import { githubBodyParts, githubMediaUrl } from './github-media'
import { loadGithubMedia } from './github-media-loader.macos'
import { GuidedMarkdown } from './guided-markdown'
import { ImagePreviewTrigger } from './image-viewer'
import styles from './github-markdown.style'

const Badge = createButton(() => styles.badge)
const Original = createButton(() => styles.link)

function openLink(target: string) {
  const url = githubMediaUrl(target)
  if (url) NSWorkspace.shared.open(url)
}

function GithubImage({ url, alt, link }: { url: string; alt: string; link?: string }) {
  const locale = useContext(DesktopLanguage)
  const [path, setPath] = useState<string | null>()
  useEffect(() => loadGithubMedia(url, setPath), [url])
  if (path === undefined)
    return (
      <div role="status" className={styles.loading}>
        <svg
          className={styles.spinner}
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <path d="M21 12a9 9 0 1 1-9-9" />
        </svg>
        {desktopText(locale, 'github.loading_media')}
      </div>
    )
  const name = alt || desktopText(locale, 'speed_reader.image')
  if (!path) return <Original onClick={() => openLink(link ?? url)}>{name}</Original>
  const image = <img src={path} alt={name} className={styles.image} onError={() => setPath(null)} />
  if (link)
    return (
      <Badge aria-label={name} onClick={() => openLink(link)}>
        {image}
      </Badge>
    )
  return (
    <ImagePreviewTrigger source={path} name={name}>
      {image}
    </ImagePreviewTrigger>
  )
}

export function GithubMarkdown({ source }: { source: string }) {
  const parts = useMemo(() => githubBodyParts(source), [source])
  return (
    <>
      {parts.map((part, i) =>
        'source' in part ? (
          <GuidedMarkdown key={i} source={part.source} onLinkPress={openLink} />
        ) : (
          <GithubImage key={i + ':' + part.url} {...part} />
        ),
      )}
    </>
  )
}
