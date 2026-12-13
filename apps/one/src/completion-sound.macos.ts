import { AVAudioPlayer } from 'one/macos/AVFAudio'

const names = new Set(['bleep', 'gentle', 'bubble', 'chime', 'retro', 'crystal'])
let player: AVAudioPlayer | undefined
let generation = 0

/** Play the desktop's bundled completion sound without blocking a task update. */
export async function playCompletionSound(requested: string, volume: number) {
  const name = names.has(requested) ? requested : 'gentle'
  const request = ++generation
  const response = await fetch(`/sounds/${name}.mp3`)
  if (!response.ok) throw new Error('Could not load the completion sound.')
  const data = await response.arrayBuffer()
  if (request !== generation) return
  const next = AVAudioPlayer.initData(data)
  next.volume = Math.min(
    2,
    Math.max(0, volume * (name === 'retro' || name === 'crystal' ? 0.5 : 1)),
  )
  player?.stop()
  if (next.play()) player = next
}
