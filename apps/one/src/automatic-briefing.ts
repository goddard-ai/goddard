import type { AgentSession, WakuClient } from '@waku/client'
import { panelTaskEligible } from './panel-layout'
import { routingReady } from './auto-route'
import { materializeLiveTranscript } from './live-transcript'
import { briefingReply, briefingTail, type ManualBriefing } from './manual-briefing'
import { summarizeBriefing, synthesizeSpeech } from './speech-gateway'
import { readSavedTranscript } from './transcript-data'
import { transcriptRows } from './transcript-rows'
import { turnEvaluation } from './turn-evaluation'
import type { VoiceBriefingSettings } from './voice-briefing-settings'

type Candidate = {
  id: string
  text: string
  evaluation?: ReturnType<typeof turnEvaluation>
  approved?: boolean
  summary?: string
  failed?: boolean
}
type Batch = {
  client: WakuClient
  id: string
  history: number
  candidates: Candidate[]
  revision: number
  reading: boolean
  eagerUsed: boolean
  resolving: boolean
  controller: AbortController
  pending?: string
  clearPending?: () => void
  target?: Candidate
  claimed?: Candidate
  waiting?: ArrayBuffer
  done: boolean
}
type Ports = {
  desktop: WakuClient
  player: ManualBriefing
  clock?: () => Date
  summarize?: typeof summarizeBriefing
  voice?: typeof synthesizeSpeech
}

export function quietHours(settings: VoiceBriefingSettings, now: Date) {
  const window = settings.voice_briefing_sleep_window
  if (!settings.voice_briefing_autoplay || !window) return false
  const minute = now.getHours() * 60 + now.getMinutes()
  const { start_minute: start, end_minute: end } = window
  return start <= end ? minute >= start && minute < end : minute >= start || minute < end
}

async function approve(
  client: WakuClient,
  session: string,
  item: Candidate,
  criteria: string,
  signal: AbortSignal,
) {
  if (!item.evaluation) return true
  try {
    const config = await client.request({ type: 'getSettings' })
    if (signal.aborted || !client.connected) return false
    if (config.type !== 'settings' || !routingReady(config.settings)) return true
    const instructions =
      'Should the user proactively hear a short spoken briefing when they return to this task? ' +
      (criteria.trim()
        ? 'Apply these criteria from the user: ' + criteria.trim()
        : "Answer true when the turn's reply warrants the interruption — a decision only the user can make, a failure or surprise worth flagging — and false when it is routine or self-explanatory.")
    const response = await client.request(
      {
        type: 'evaluate',
        state: item.evaluation,
        questions: { brief: { type: 'noul', instructions, criteria: null } },
        feature: 'voice-briefing-gate',
        timeoutSecs: null,
      },
      session,
    )
    const answer = response.type === 'evaluation' ? response.evaluation.answers.brief : null
    return answer?.type !== 'noul' || answer.noul >= 0.5
  } catch {
    return true
  }
}

// A catalog snapshot establishes a baseline. Only a subsequent off-screen
// completion can create work. Each host owns its own session and history IDs.
export function automaticBriefings({
  desktop,
  player,
  clock = () => new Date(),
  summarize = summarizeBriefing,
  voice = synthesizeSpeech,
}: Ports) {
  const hosts = new Map<
    WakuClient,
    Map<string, Pick<AgentSession, 'status' | 'history_generation' | 'last_reply_at'>>
  >()
  const batches = new Set<Batch>()
  const heard = new Set<string>()
  const prepared = new Map<Candidate, ArrayBuffer>()
  let selected: { client: WakuClient; id: string; history: number } | undefined
  let focused = false
  let settings: VoiceBriefingSettings | undefined
  const queued = new Set<Batch>()
  let activeJobs = 0
  let enabledKey = ''
  function viewed(batch: Batch) {
    return (
      focused &&
      selected?.client === batch.client &&
      selected.id === batch.id &&
      selected.history === batch.history
    )
  }
  function valid(batch: Batch) {
    return (
      !batch.controller.signal.aborted && batch.client.connected && desktop.connected && !!settings
    )
  }
  function pending(batch: Batch, id?: string) {
    if (batch.pending === id) return
    batch.clearPending?.()
    batch.pending = id
    batch.clearPending = id ? player.pending(id) : undefined
  }
  function retire(batch: Batch) {
    if (batch.waiting) player.waiting()
    batch.controller.abort()
    queued.delete(batch)
    pending(batch)
    for (const item of batch.candidates) prepared.delete(item)
    batches.delete(batch)
  }
  function remember(id: string) {
    heard.add(id)
    if (heard.size > 256) heard.delete(heard.values().next().value!)
  }
  function finish(batch: Batch) {
    batch.done = true
    pending(batch)
    if (batch.claimed) remember(batch.claimed.id)
  }
  function refresh() {
    if (!settings) return
    const quiet = quietHours(settings, clock())
    player.quiet(quiet)
    for (const batch of batches) {
      if (!valid(batch) || !viewed(batch) || !batch.waiting || !batch.claimed) continue
      if (quiet) {
        player.waiting(() => {
          batch.waiting = undefined
          player.waiting()
          finish(batch)
        })
        return
      }
      player.waiting()
      if (player.deferBriefing?.(refresh, batch.controller.signal)) return
      const audio = batch.waiting
      batch.waiting = undefined
      finish(batch)
      player.autoplay(batch.claimed.id, audio)
    }
  }
  function manual(id: string) {
    remember(id)
    let cancel = false
    for (const batch of batches) {
      if (!viewed(batch)) continue
      cancel ||= batch.pending === id
      retire(batch)
    }
    return cancel
  }

  async function resolve(batch: Batch, config: VoiceBriefingSettings) {
    const gateway = player.engine(config)
    if (!gateway) return
    const signal = batch.controller.signal
    const revision = batch.revision
    const credentials = await desktop.request({ type: 'getSettings' })
    if (
      !valid(batch) ||
      credentials.type !== 'settings' ||
      !credentials.settings.inference?.[gateway.provider]?.credentialConfigured
    )
      return
    for (const item of [...batch.candidates].reverse()) {
      if (!valid(batch) || batch.done || batch.reading) return
      if (heard.has(item.id) || item.approved === false) continue
      batch.target = item
      if (viewed(batch)) pending(batch, item.id)
      if (item.approved === undefined) {
        item.approved =
          !config.voice_briefing_gate_enabled ||
          (await approve(
            batch.client,
            batch.id,
            item,
            config.voice_briefing_gate_instructions,
            signal,
          ))
        item.evaluation = undefined
      }
      if (!valid(batch) || revision !== batch.revision) return
      if (!item.approved) continue
      if (viewed(batch)) batch.claimed = item
      if (item.failed) return
      if (!item.summary) {
        item.summary =
          (await summarize(
            desktop,
            gateway.provider,
            config.voice_briefing_summary_model,
            config.voice_briefing_summary_instructions,
            item.text,
            signal,
          )) ?? undefined
        if (!valid(batch)) return
        if (!item.summary) {
          item.failed = true
          return
        }
      }
      if (revision !== batch.revision) return
      let audio = prepared.get(item)
      if (!audio) {
        if (!viewed(batch) && batch.eagerUsed) return
        if (!viewed(batch)) batch.eagerUsed = true
        const [bytes] = await voice(desktop, gateway, [item.summary], signal)
        if (!valid(batch) || !bytes) return
        audio = bytes
        prepared.set(item, audio)
        if (prepared.size > 8) prepared.delete(prepared.keys().next().value!)
      }
      if (viewed(batch) && !batch.reading && revision === batch.revision) {
        batch.claimed = item
        pending(batch)
        player.prepared(item.id, audio)
        batch.waiting = audio
        refresh()
      }
      return
    }
  }
  function advance(batch: Batch) {
    if (
      !settings ||
      !valid(batch) ||
      batch.done ||
      batch.waiting ||
      batch.reading ||
      batch.resolving
    )
      return
    if (!viewed(batch) && !settings.voice_briefing_eager) return
    if (!batch.candidates.length) return
    if (activeJobs >= 4) {
      queued.add(batch)
      return
    }
    queued.delete(batch)
    const revision = batch.revision
    batch.resolving = true
    activeJobs++
    void resolve(batch, settings)
      .catch(() => {})
      .finally(() => {
        activeJobs--
        batch.resolving = false
        batch.target = undefined
        if (valid(batch)) {
          pending(batch)
          if (revision !== batch.revision) advance(batch)
          else if (viewed(batch) && !batch.reading && !batch.waiting) batch.done = true
        }
        for (const next of queued) {
          if (activeJobs >= 4) break
          queued.delete(next)
          advance(next)
        }
      })
  }
  async function capture(batch: Batch, task: AgentSession) {
    batch.reading = true
    const revision = ++batch.revision
    try {
      const saved = await readSavedTranscript(batch.client, task.id)
      if (!valid(batch) || batch.revision !== revision) return
      const session =
        saved.kind === 'legacy'
          ? saved.session
          : materializeLiveTranscript(task, saved.window).session
      if ((session.history_generation ?? 0) !== batch.history) return
      const row = transcriptRows(saved).findLast(
        (row) =>
          row.kind === 'message' && row.message.role === 'assistant' && !row.message.streaming,
      )
      if (!row || row.kind !== 'message') return
      const reply = briefingReply(row)
      if (!reply || heard.has(reply.id) || batch.candidates.some((c) => c.id === reply.id)) return
      const text = briefingTail(reply.text)
      if (Array.from(text.slice(0, 600)).length < 300) return
      const turn = row.message.turn_id
      const evaluation =
        settings?.voice_briefing_gate_enabled && turn ? turnEvaluation(session, turn) : undefined
      batch.candidates.push({ id: reply.id, text, evaluation })
      if (batch.candidates.length > 16) prepared.delete(batch.candidates.shift()!)
    } catch {
      // An unreadable or incomplete transcript cannot be sent for synthesis.
    } finally {
      if (batch.revision === revision) {
        batch.reading = false
        advance(batch)
      }
    }
  }
  function observe(client: WakuClient, tasks: readonly AgentSession[]) {
    const previous = hosts.get(client)
    const next = new Map<
      string,
      Pick<AgentSession, 'status' | 'history_generation' | 'last_reply_at'>
    >()
    hosts.set(client, next)
    for (const task of tasks) {
      // Only tasks with a matching playback surface may authorize eager work.
      if (!panelTaskEligible(task)) continue
      const { id, status, history_generation, last_reply_at } = task
      next.set(id, { status, history_generation, last_reply_at })
      const old = previous?.get(id)
      if (!settings || !old || old.history_generation !== history_generation || !client.connected)
        continue
      if (status !== 'idle' && status !== 'failed') continue
      if (
        !['working', 'waiting', 'connecting', 'background'].includes(old.status) &&
        !(last_reply_at != null && last_reply_at > (old.last_reply_at ?? 0))
      )
        continue
      if (focused && selected?.client === client && selected.id === id) continue
      const history = history_generation ?? 0
      let batch = [...batches].find(
        (b) => b.client === client && b.id === id && b.history === history,
      )
      if (!batch) {
        batch = {
          client,
          id,
          history,
          candidates: [],
          reading: false,
          revision: 0,
          eagerUsed: false,
          resolving: false,
          controller: new AbortController(),
          done: false,
        }
        batches.add(batch)
      }
      void capture(batch, task)
    }
    for (const batch of batches)
      if (
        batch.client === client &&
        (!next.has(batch.id) || (next.get(batch.id)?.history_generation ?? 0) !== batch.history)
      )
        retire(batch)
  }
  function disconnect(client: WakuClient) {
    hosts.delete(client)
    for (const batch of batches) if (batch.client === client) retire(batch)
  }
  function visit(
    client: WakuClient | null,
    id: string | undefined,
    history: number,
    active: boolean,
  ) {
    const prior = [...batches].find(viewed)
    const departed =
      focused &&
      (!active ||
        selected?.client !== client ||
        selected?.id !== id ||
        selected?.history !== history)
    if (departed) {
      if (prior) retire(prior)
      player.stopAutomatic()
    }
    selected = client && id ? { client, id, history } : undefined
    focused = active
    const batch = [...batches].find(viewed)
    if (!batch || batch === prior) return
    if (player.transport.active) batch.done = true
    else if (batch.resolving && batch.target) pending(batch, batch.target.id)
    else advance(batch)
  }
  function configure(next: VoiceBriefingSettings) {
    const gateway = player.engine(next)
    const enabled =
      next.voice_briefing_enabled &&
      next.voice_briefing_autoplay &&
      gateway &&
      next.voice_briefing_summary_model.trim()
    const key = enabled
      ? JSON.stringify([
          gateway,
          next.voice_briefing_summary_model,
          next.voice_briefing_summary_instructions,
          next.voice_briefing_gate_enabled,
          next.voice_briefing_gate_instructions,
        ])
      : ''
    if (settings?.voice_briefing_eager && !next.voice_briefing_eager) {
      for (const batch of batches)
        if (!viewed(batch) && batch.resolving) {
          const keep = batch.candidates.map(({ id, text, evaluation, approved }) => ({
            id,
            text,
            evaluation,
            approved,
          }))
          retire(batch)
          batches.add({
            ...batch,
            candidates: keep,
            controller: new AbortController(),
            resolving: false,
            reading: false,
            target: undefined,
          })
        }
    }
    if (key !== enabledKey) {
      for (const batch of batches) retire(batch)
      player.stopAutomatic()
    }
    enabledKey = key
    settings = enabled ? next : undefined
    player.onManual(manual)
  }
  function reset() {
    for (const batch of batches) retire(batch)
    hosts.clear()
    heard.clear()
    settings = undefined
    selected = undefined
    focused = false
    player.onManual()
    player.stopAutomatic()
  }
  return { observe, disconnect, visit, configure, refresh, reset }
}
