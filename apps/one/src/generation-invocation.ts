import type { AgentSession, WakuClient } from '@waku/client'

export async function generationInvocation(
  client: WakuClient,
  task: AgentSession | null,
  unavailable: string,
  current: () => boolean,
) {
  if (!task) throw new Error(unavailable)
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  if (!current()) throw new Error('The selected checkout changed.')
  const probe = await client.request({
    type: 'probeProvider',
    provider: task.provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
    discoverModels: false,
    probeVersion: false,
  })
  if (probe.type !== 'providerProbe' || !probe.probe.installed || !probe.probe.path)
    throw new Error(unavailable)
  if (!current()) throw new Error('The selected checkout changed.')
  return {
    provider: task.provider,
    binary: probe.probe.path,
    model: task.model ?? null,
    reasoning_effort: task.reasoning_effort ?? null,
  }
}

export const generationProviders: Record<AgentSession['provider'], string> = {
  antigravity: 'Antigravity CLI',
  amp: 'Amp',
  claude: 'Claude Code',
  codex: 'Codex CLI',
  copilot: 'GitHub Copilot',
  cursor: 'Cursor CLI',
  deepSeek: 'DeepSeek Harness',
  devin: 'Devin CLI',
  droid: 'Droid',
  fx: 'Fx',
  openCode: 'OpenCode',
  goose: 'Goose',
  grok: 'Grok Build',
  kimi: 'Kimi Code',
  muse: 'Muse Code',
  ohMyPi: 'Oh My Pi',
  pi: 'Pi',
}
