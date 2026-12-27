import type { ProviderKind } from '@waku/client'

// Mirrors ProviderKind::setup in crates/waku-protocol/src/model.rs.
type Setup = {
  install: string
  update?: string
  sign_in?: string
  api_key_env?: string
  docs_url: string
}
export const setups: Record<ProviderKind, Setup> = {
  antigravity: {
    install: 'curl -fsSL https://antigravity.google/cli/install.sh | bash',
    update: 'agy update',
    sign_in: 'agy',
    api_key_env: 'GEMINI_API_KEY',
    docs_url: 'https://antigravity.google/docs/cli/overview',
  },
  amp: {
    install: 'curl -fsSL https://ampcode.com/install.sh | bash',
    update: 'amp update',
    sign_in: 'amp login',
    api_key_env: 'AMP_API_KEY',
    docs_url: 'https://ampcode.com/manual',
  },
  claude: {
    install: 'curl -fsSL https://claude.ai/install.sh | bash',
    update: 'claude update',
    sign_in: 'claude auth login',
    api_key_env: 'ANTHROPIC_API_KEY',
    docs_url: 'https://code.claude.com/docs/en/install',
  },
  codex: {
    install: 'curl -fsSL https://chatgpt.com/codex/install.sh | sh',
    update: 'codex update',
    sign_in: 'codex login',
    docs_url: 'https://developers.openai.com/codex/cli',
  },
  copilot: {
    install: 'npm install -g @github/copilot',
    update: 'copilot update',
    sign_in: 'copilot',
    api_key_env: 'COPILOT_GITHUB_TOKEN',
    docs_url: 'https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli',
  },
  cursor: {
    install: 'curl -fsSL https://cursor.com/install | bash',
    update: 'cursor-agent update',
    sign_in: 'cursor-agent login',
    api_key_env: 'CURSOR_API_KEY',
    docs_url: 'https://cursor.com/docs/cli/installation',
  },
  deepSeek: {
    install: 'npm install -g @deepseek-ai/dsh',
    api_key_env: 'DEEPSEEK_API_KEY',
    docs_url: 'https://github.com/deepseek-ai/deepseek-harness',
  },
  devin: {
    install: 'curl -fsSL https://cli.devin.ai/install.sh | bash',
    update: 'devin update',
    sign_in: 'devin auth login',
    docs_url: 'https://docs.devin.ai/cli',
  },
  droid: {
    install: 'curl -fsSL https://app.factory.ai/cli | sh',
    sign_in: 'droid',
    api_key_env: 'FACTORY_API_KEY',
    docs_url: 'https://docs.factory.ai/droid-cli/quickstart',
  },
  fx: {
    install: 'curl -fsSL https://fx.sh/setup.sh | bash',
    update: 'fx upgrade',
    sign_in: 'fx login',
    api_key_env: 'AI_GATEWAY_API_KEY',
    docs_url: 'https://fx.sh/docs/getting-started/installation',
  },
  openCode: {
    install: 'curl -fsSL https://opencode.ai/install | bash',
    update: 'opencode upgrade',
    sign_in: 'opencode auth login',
    docs_url: 'https://opencode.ai/docs',
  },
  goose: {
    install:
      'curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash',
    update: 'goose update',
    sign_in: 'goose configure',
    docs_url: 'https://aaif-goose.github.io/goose/',
  },
  grok: {
    install: 'curl -fsSL https://x.ai/cli/install.sh | bash',
    sign_in: 'grok login',
    api_key_env: 'XAI_API_KEY',
    docs_url: 'https://docs.x.ai/build/overview',
  },
  kimi: {
    install: 'curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash',
    sign_in: 'kimi login',
    docs_url: 'https://www.kimi.com/code/docs/en/kimi-code-cli/guides/getting-started.html',
  },
  muse: {
    install: 'curl -fsSL https://dev.meta.ai/install.sh | sh',
    sign_in: 'muse login',
    docs_url: 'https://meta-models.github.io/muse-code-sdk',
  },
  ohMyPi: {
    install: 'curl -fsSL https://omp.sh/install | sh',
    sign_in: 'omp auth-broker login',
    docs_url: 'https://github.com/can1357/oh-my-pi',
  },
  pi: {
    install: 'curl -fsSL https://pi.dev/install.sh | sh',
    update: 'pi update',
    sign_in: 'pi',
    docs_url: 'https://pi.dev/docs/latest',
  },
}
export function setupSteps(kind: ProviderKind, installed: boolean) {
  const setup = setups[kind]
  const steps: {
    label: 'providers.install_label' | 'providers.update_label' | 'providers.sign_in_label'
    command: string
  }[] = [
    installed
      ? { label: 'providers.update_label', command: setup.update ?? setup.install }
      : { label: 'providers.install_label', command: setup.install },
  ]
  if (setup.sign_in) steps.push({ label: 'providers.sign_in_label', command: setup.sign_in })
  return steps
}
