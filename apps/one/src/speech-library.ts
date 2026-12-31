import type { EvalQuestion, WakuClient } from '@waku/client'
import { routingReady } from './auto-route'
import { synthesizeSpeech, type SpeechEngine } from './speech-gateway'
import { phononVoices } from './voice-briefing-settings'

type Source = Pick<WakuClient, 'request'>
type Clip = { id: string; text: string; file: string; expiresAt: number }
export type SpeechStorage = {
  index(): string | null
  save(index: string): void
  read(file: string): ArrayBuffer | null
  create(file: string, audio: ArrayBuffer): void
  remove(file: string): void
}
const ttl = 30 * 24 * 60 * 60
const newClip = 'synthesize a new clip'
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
const key = (text: string) => text.trim().replace(/\s+/gu, ' ').toLowerCase()
const tokens = (text: string) =>
  new Set(
    text
      .toLowerCase()
      .split(/[^\p{L}\p{N}]+/u)
      .filter(Boolean),
  )

export async function speechDirectory(engine: SpeechEngine, remote: string | null) {
  let path = 'speech'
  // Never offer another host's saved phrases as Jev candidates.
  if (remote !== null) {
    const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(remote))
    path +=
      '/hosts/' +
      Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('')
  }
  if ('phonon' in engine)
    path += '/phonon/' + (Object.hasOwn(phononVoices, engine.voice) ? engine.voice : 'default')
  return path
}

function load(storage: SpeechStorage): Clip[] {
  const raw = storage.index()
  if (raw === null) return []
  const { clips, ...extra } = JSON.parse(raw)
  // A malformed or newer index must not authorize file deletion or be overwritten.
  if (!Array.isArray(clips) || Object.keys(extra).length) throw Error('Unreadable speech index')
  return clips.map(({ id, text, file, expiresAt = 0, ...fields }) => {
    if (
      Object.keys(fields).length ||
      typeof id !== 'string' ||
      !uuid.test(id) ||
      typeof text !== 'string' ||
      (file !== id + '.mp3' && file !== id + '.wav') ||
      !Number.isSafeInteger(expiresAt) ||
      expiresAt < 0
    )
      throw Error('Invalid speech clip')
    return { id, text, file, expiresAt }
  })
}

function prune(clips: Clip[], now: number) {
  if (clips.length <= 256) return clips
  const alive = clips.filter((clip) => clip.expiresAt > now)
  if (alive.length <= 256) return alive
  const expired = new Set(
    [...alive].sort((a, b) => a.expiresAt - b.expiresAt).slice(0, alive.length - 256),
  )
  return alive.filter((clip) => !expired.has(clip))
}

function candidates(clips: Clip[], text: string) {
  const wanted = tokens(text)
  return clips
    .filter((clip) => clip.text !== newClip)
    .map((clip, index) => {
      let score = 0
      for (const word of tokens(clip.text)) if (wanted.has(word)) score++
      return { clip, index, score }
    })
    .sort((a, b) => b.score - a.score || b.index - a.index)
    .slice(0, 16)
    .map((item) => item.clip)
}

async function match(
  source: Source,
  parts: readonly string[],
  clips: Clip[],
  resolved: (Clip | undefined)[],
) {
  const questions: Record<string, EvalQuestion> = {}
  const choices = new Map<number, Clip[]>()
  for (const [index, part] of parts.entries()) {
    if (resolved[index]) continue
    const options = candidates(clips, part)
    if (!options.length) continue
    choices.set(index, options)
    questions['part-' + index] = {
      type: 'choice',
      instructions: `The user's assistant wants to voice this fragment aloud: "${part}". Which saved clip's spoken text voices it faithfully — the same words or a natural spoken equivalent? Pick a clip only when it is a suitable stand-in; otherwise pick "${newClip}".`,
      criteria: {
        ...Object.fromEntries(options.map((clip) => [clip.text, null])),
        [newClip]: 'No saved clip voices this fragment — synthesize a new one',
      },
    }
  }
  if (!choices.size) return
  const response = await source.request({
    type: 'evaluate',
    feature: 'boss-speech',
    timeoutSecs: null,
    questions,
    state: {
      utterance: parts.join(''),
      task: 'Pick which saved voice clips, if any, voice each fragment so the audio can be reused instead of regenerated.',
    },
  })
  if (response.type !== 'evaluation') return
  for (const [index, options] of choices) {
    const answer = response.evaluation.answers['part-' + index]
    if (
      answer?.type === 'choice' &&
      (answer.confidence ?? 0) >= 0.5 &&
      (answer.probabilities[answer.choice] ?? 0) >= 0.7
    )
      resolved[index] = options.find((clip) => clip.text === answer.choice)
  }
}

// Reload at commit so overlapping requests never replace each other's entries.
// Publish the index before evicting old files. Cache failures cannot stop playback.
function persist(
  storage: SpeechStorage,
  used: Set<string>,
  broken: Set<string>,
  fresh: Map<Clip, ArrayBuffer>,
  now: number,
) {
  const before = load(storage)
  let clips = prune(before, now).filter((clip) => !broken.has(clip.id))
  for (const clip of clips) if (used.has(clip.id)) clip.expiresAt = now + ttl
  for (const clip of fresh.keys()) clips = prune([...clips, clip], now)
  const keep = new Set(clips.map((clip) => clip.file))
  const written: string[] = []
  try {
    for (const [clip, audio] of fresh)
      if (keep.has(clip.file)) {
        storage.create(clip.file, audio)
        written.push(clip.file)
      }
    storage.save(JSON.stringify({ clips }, null, 2))
  } catch {
    for (const file of written) storage.remove(file)
    return
  }
  for (const clip of before) if (!keep.has(clip.file)) storage.remove(clip.file)
}

export async function resolveBossSpeech(
  storage: SpeechStorage | null,
  source: Source,
  engine: SpeechEngine,
  parts: readonly string[],
  signal: AbortSignal,
  post?: Parameters<typeof synthesizeSpeech>[4],
) {
  if (!storage || signal.aborted || !parts.length)
    return synthesizeSpeech(source, engine, parts, signal, post)
  const now = Math.floor(Date.now() / 1000)
  let clips: Clip[]
  try {
    clips = prune(load(storage), now)
  } catch {
    return synthesizeSpeech(source, engine, parts, signal, post)
  }
  const exact = new Map<string, Clip>()
  for (const clip of clips) {
    const normalized = key(clip.text)
    if (!exact.has(normalized)) exact.set(normalized, clip)
  }
  const resolved = parts.map((text) => exact.get(key(text)))
  const unmatched = clips.length > 0 && resolved.includes(undefined)
  if (unmatched || !('phonon' in engine)) {
    const config = await source.request({ type: 'getSettings' }).catch(() => null)
    if (signal.aborted) return []
    const settings = config?.type === 'settings' ? config.settings : null
    if (!('phonon' in engine) && !settings?.inference?.[engine.provider]?.credentialConfigured)
      return []
    if (unmatched && settings && routingReady(settings))
      await match(source, parts, clips, resolved).catch(() => {})
  }
  if (signal.aborted) return []
  const audio: ArrayBuffer[] = []
  const used = new Set<string>()
  const broken = new Set<string>()
  const missing: number[] = []
  for (const [index, clip] of resolved.entries()) {
    if (clip) {
      try {
        const bytes = storage.read(clip.file)
        if (bytes?.byteLength) {
          audio[index] = bytes
          used.add(clip.id)
          continue
        }
        broken.add(clip.id)
      } catch {}
    }
    missing.push(index)
  }
  const fresh = new Map<Clip, ArrayBuffer>()
  if (missing.length) {
    const generated = await synthesizeSpeech(
      source,
      engine,
      missing.map((i) => parts[i]!),
      signal,
      post,
    )
    if (signal.aborted || generated.length !== missing.length) return []
    for (const [i, index] of missing.entries()) {
      const id = crypto.randomUUID()
      const file = id + '.' + ('phonon' in engine ? 'wav' : engine.format)
      audio[index] = generated[i]!
      fresh.set({ id, text: parts[index]!, file, expiresAt: now + ttl }, audio[index]!)
    }
  }
  try {
    persist(storage, used, broken, fresh, now)
  } catch {}
  return audio
}
