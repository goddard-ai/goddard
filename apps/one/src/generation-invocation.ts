import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import { sidebarProviderModels } from './sidebar-model-detail'

// Mirror waku_protocol::git::commit_generation_model.
export function pinnedModel(provider: AgentSession['provider']) {
  if (provider === 'codex') return 'gpt-5.6-luna'
  if (provider === 'claude') return 'claude-haiku-4-5'
}

export function preferredModel(models: readonly ProviderModel[]) {
  return (models.find((model) => model.is_default) ?? models[0])?.id
}

export async function generationCatalog(
  client: WakuClient,
  provider: AgentSession['provider'],
  interested?: () => boolean,
): Promise<ProviderModel[]> {
  // Catalog discovery is optional. An unavailable catalog must not disable
  // generation with the provider's own default or block a manual commit.
  return (await sidebarProviderModels(client, provider, interested).catch(() => [])) ?? []
}

export async function generationInvocation(
  client: WakuClient,
  task: AgentSession | null,
  unavailable: string,
  current: () => boolean,
  catalog?: readonly ProviderModel[],
) {
  if (!task) throw new Error(unavailable)
  const { provider, model, reasoning_effort } = task
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  if (!current()) throw new Error('The selected checkout changed.')
  const probe = await client.request({
    type: 'probeProvider',
    provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[provider] ?? null,
    discoverModels: false,
    probeVersion: false,
  })
  if (probe.type !== 'providerProbe' || !probe.probe.installed || !probe.probe.path)
    throw new Error(unavailable)
  if (!current()) throw new Error('The selected checkout changed.')
  // Both shell commands and commit messages use the same daemon one-shot
  // invocation. It pins Claude and Codex itself, so skip discovery for them.
  let selected = model ?? null
  if (selected == null && !pinnedModel(provider)) {
    const models = catalog ?? (await generationCatalog(client, provider))
    if (!current()) throw new Error('The selected checkout changed.')
    selected = preferredModel(models) ?? null
  }
  return {
    provider,
    binary: probe.probe.path,
    model: selected,
    reasoning_effort: reasoning_effort ?? null,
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
