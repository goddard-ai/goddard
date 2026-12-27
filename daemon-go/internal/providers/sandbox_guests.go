package providers

// SandboxGuest mirrors the VM checkpoint, endpoint restrictions and login
// invocation in waku-exec's sandbox guest specifications.
type SandboxGuest struct {
	Binary, Checkpoint, Install string
	Hosts, Login, AuthPaths     []string
}

var sandboxGuests = map[string]SandboxGuest{
	"codex": {
		Binary:     "/usr/local/bin/codex",
		Checkpoint: "waku-provider-codex",
		Hosts:      []string{"api.openai.com", "*.openai.com", "chatgpt.com", "*.chatgpt.com", "auth.openai.com"},
		Login:      []string{"login", "--device-auth"},
		AuthPaths:  []string{".codex/auth.json"},
		Install:    "set -eux; apt-get update; apt-get install -y bubblewrap; cd /tmp; curl -fsSL https://github.com/openai/codex/releases/latest/download/codex-aarch64-unknown-linux-musl.tar.gz -o codex.tar.gz; mkdir -p codex-pkg; tar -xzf codex.tar.gz -C codex-pkg; bin=$(find codex-pkg -type f -name 'codex*' | head -1); install -m 755 \"$bin\" /usr/local/bin/codex; codex --version",
	},
	"claude": {
		Binary:     "/usr/local/bin/claude",
		Checkpoint: "waku-provider-claude",
		Hosts:      []string{"api.anthropic.com", "statsig.anthropic.com", "claude.ai", "*.claude.ai"},
		Login:      []string{"auth", "login"},
		AuthPaths:  []string{".claude/.credentials.json"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://claude.ai/install.sh | bash; install -m 755 /.local/bin/claude /usr/local/bin/claude; claude --version",
	},
	"amp": {
		Binary:     "/usr/local/bin/amp",
		Checkpoint: "waku-provider-amp",
		Hosts:      []string{"ampcode.com", "*.ampcode.com"},
		Login:      []string{"login"},
		AuthPaths:  []string{".config/amp", ".amp"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://ampcode.com/install.sh | bash || true; command -v amp >/dev/null || { bin=$(find /.local /.amp /opt -maxdepth 4 -name amp 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/amp; }; amp --version",
	},
	"cursor": {
		Binary:     "/usr/local/bin/cursor-agent",
		Checkpoint: "waku-provider-cursor",
		Hosts:      []string{"cursor.com", "*.cursor.com", "cursor.sh", "*.cursor.sh"},
		Login:      []string{"login"},
		AuthPaths:  []string{".config/cursor-agent", ".cursor-agent"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://cursor.com/install | bash || true; cp -a /.local/share/cursor-agent /opt/cursor-agent; bin=$(find /opt/cursor-agent -type f \\( -name cursor-agent -o -name agent \\) | head -1); ln -sf \"$bin\" /usr/local/bin/cursor-agent; cursor-agent --version",
	},
	"devin": {
		Binary:     "/usr/local/bin/devin",
		Checkpoint: "waku-provider-devin",
		Hosts:      []string{"api.devin.ai", "app.devin.ai", "*.devin.ai", "server.codeium.com", "*.codeium.com"},
		Login:      []string{"auth", "login", "--force-manual-token-flow"},
		AuthPaths:  []string{".local/share/devin/credentials.toml"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://cli.devin.ai/install.sh | bash || true; ln -sfn /.local/bin/devin /usr/local/bin/devin; devin --version",
	},
	"droid": {
		Binary:     "/usr/local/bin/droid",
		Checkpoint: "waku-provider-droid",
		Hosts:      []string{"factory.ai", "*.factory.ai"},
		Login:      []string{},
		AuthPaths:  []string{".factory", ".config/droid"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://app.factory.ai/cli | sh || true; command -v droid >/dev/null || { bin=$(find /.local /opt /usr/local -maxdepth 4 -name droid 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/droid; }; droid --version",
	},
	"fx": {
		Binary:     "/usr/local/bin/fx",
		Checkpoint: "waku-provider-fx",
		Hosts:      []string{"ai-gateway.vercel.sh", "vercel.com", "*.vercel.com", "*.vercel.sh", "fx.sh", "*.fx.sh", "api.openai.com", "*.openai.com", "chatgpt.com", "*.chatgpt.com", "api.x.ai", "*.x.ai"},
		Login:      []string{"login"},
		AuthPaths:  []string{".config/fx", ".fx"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://fx.sh/setup.sh | bash || true; command -v fx >/dev/null || { bin=$(find /.local /opt /usr/local -maxdepth 4 -name fx 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/fx; }; fx --version",
	},
	"goose": {
		Binary:     "/usr/local/bin/goose",
		Checkpoint: "waku-provider-goose",
		Hosts:      []string{"api.anthropic.com", "*.anthropic.com", "api.openai.com", "*.openai.com", "chatgpt.com", "*.chatgpt.com", "generativelanguage.googleapis.com", "*.googleapis.com", "api.moonshot.cn", "api.moonshot.ai", "api.deepseek.com", "api.groq.com", "api.mistral.ai", "openrouter.ai", "*.openrouter.ai", "api.x.ai", "ollama.com", "*.ollama.com", "github.com", "*.github.com", "aaif-goose.github.io"},
		Login:      []string{"configure"},
		AuthPaths:  []string{".config/goose"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates bzip2; curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash || true; command -v goose >/dev/null || { bin=$(find /.local /opt /usr/local -maxdepth 4 -name goose 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/goose; }; goose --version",
	},
	"grok": {
		Binary:     "/usr/local/bin/grok",
		Checkpoint: "waku-provider-grok",
		Hosts:      []string{"x.ai", "*.x.ai"},
		Login:      []string{"login", "--device-auth"},
		AuthPaths:  []string{".grok", ".config/grok"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://x.ai/cli/install.sh | bash || true; command -v grok >/dev/null || { bin=$(find /.local /opt /usr/local -maxdepth 4 -name grok 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/grok; }; grok --version",
	},
	"kimi": {
		Binary:     "/usr/local/bin/kimi",
		Checkpoint: "waku-provider-kimi",
		Hosts:      []string{"api.moonshot.ai", "*.moonshot.ai", "api.moonshot.cn", "*.moonshot.cn", "kimi.com", "*.kimi.com"},
		Login:      []string{"login"},
		AuthPaths:  []string{".kimi", ".config/kimi"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash || true; command -v kimi >/dev/null || { bin=$(find /.local /.kimi-code /opt /usr/local -maxdepth 4 -name kimi 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/kimi; }; kimi --version",
	},
	"ohMyPi": {
		Binary:     "/usr/local/bin/omp",
		Checkpoint: "waku-provider-ohmypi",
		Hosts:      []string{"omp.sh", "*.omp.sh"},
		Login:      []string{"auth-broker", "login"},
		AuthPaths:  []string{".omp", ".config/omp"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://omp.sh/install | sh || true; command -v omp >/dev/null || { bin=$(find /.local /opt /usr/local -maxdepth 4 -name omp 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/omp; }; omp --version",
	},
	"pi": {
		Binary:     "/usr/local/bin/pi",
		Checkpoint: "waku-provider-pi",
		Hosts:      []string{"pi.dev", "*.pi.dev"},
		Login:      []string{},
		AuthPaths:  []string{".pi", ".config/pi"},
		Install:    "set -eux; apt-get update; apt-get install -y curl ca-certificates; curl -fsSL https://mise.jdx.dev/install.sh | sh; install -m 755 /.local/bin/mise /usr/local/bin/mise; mkdir -p /opt/mise /opt/mise-config; export MISE_DATA_DIR=/opt/mise MISE_CONFIG_DIR=/opt/mise-config MISE_GLOBAL_CONFIG_FILE=/opt/mise-config/config.toml; mise use -g node@lts; export PATH=/opt/mise/shims:$PATH; curl -fsSL https://pi.dev/install.sh | sh || true; command -v pi >/dev/null || { bin=$(find /.local /.pi /opt /usr/local -maxdepth 8 -name pi 2>/dev/null | head -1); ln -sf \"$bin\" /usr/local/bin/pi; }; pi --version",
	},
}
