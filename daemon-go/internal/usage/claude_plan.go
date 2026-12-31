package usage

import (
	"context"
	"encoding/json"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

func claudeCredentials(ctx context.Context) (object, error) {
	var raw []byte
	if runtime.GOOS == "darwin" {
		read, cancel := context.WithTimeout(ctx, 15*time.Second)
		defer cancel()
		data, err := subprocess.Output(read, exec.CommandContext(read, "/usr/bin/security", "find-generic-password", "-s", "Claude Code-credentials", "-w"), "security:find-generic-password")
		if err == nil {
			raw = data
		}
	}
	if raw == nil {
		dir := os.Getenv("CLAUDE_CONFIG_DIR")
		if dir == "" {
			home, err := os.UserHomeDir()
			if err != nil {
				return nil, planError("no_home_directory")
			}
			dir = filepath.Join(home, ".claude")
		}
		var err error
		raw, err = os.ReadFile(filepath.Join(dir, ".credentials.json"))
		if err != nil {
			return nil, planError("claude_credentials_missing")
		}
	}
	return parseClaudeCredentials(raw)
}

func parseClaudeCredentials(raw []byte) (object, error) {
	var doc object
	if json.Unmarshal(raw, &doc) != nil {
		return nil, planError("claude_credentials_invalid")
	}
	if _, ok := doc["claudeAiOauth"]; !ok {
		return nil, planError("claude_oauth_missing")
	}
	oauth := nested(doc, "claudeAiOauth")
	if strings.TrimSpace(str(oauth, "accessToken")) == "" {
		return nil, planError("claude_access_token_missing")
	}
	return oauth, nil
}

func claudePlanLabel(subscription, tier string) any {
	words := strings.Split(strings.NewReplacer("-", "_", " ", "_").Replace(strings.ToLower(tier)), "_")
	base := strings.ToLower(subscription)
	if base == "" {
		for _, name := range []string{"max", "pro", "team", "enterprise"} {
			if slices.Contains(words, name) {
				base = name
				break
			}
		}
	}
	if base == "" {
		return nil
	}
	_, size := utf8.DecodeRuneInString(base)
	label := strings.ToUpper(base[:size]) + base[size:]
	if i := slices.Index(words, "max"); base == "max" && i >= 0 && i+1 < len(words) {
		multiple := words[i+1]
		if digits, ok := strings.CutSuffix(multiple, "x"); ok {
			if _, err := strconv.ParseUint(digits, 10, 32); err == nil {
				label += " (" + multiple + ")"
			}
		}
	}
	return label
}

func FetchClaudePlan(ctx context.Context, version *string) (object, error) {
	oauth, err := claudeCredentials(ctx)
	if err != nil {
		return nil, err
	}
	return claudePlan(ctx, oauth, version, "https://api.anthropic.com/api/oauth")
}

func claudePlan(ctx context.Context, oauth object, version *string, base string) (object, error) {
	agent := "2.1.0"
	if version != nil {
		agent = *version
	}
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+strings.TrimSpace(str(oauth, "accessToken")))
	headers.Set("User-Agent", "claude-code/"+agent)
	headers.Set("Accept", "application/json")
	headers.Set("anthropic-beta", "oauth-2025-04-20")
	status, body, err := requestPlan(ctx, base+"/usage", headers, nil)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Claude Code", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
	label := claudePlanLabel(str(oauth, "subscriptionType"), str(oauth, "rateLimitTier"))
	headers.Del("anthropic-beta")
	if status, profile, err := requestPlan(ctx, base+"/profile", headers, nil); err == nil && status == 200 {
		org := nested(profile, "organization")
		sub, matched := strings.CutPrefix(str(org, "organization_type"), "claude_")
		if !matched {
			sub = ""
		}
		if current := claudePlanLabel(sub, str(org, "rate_limit_tier")); current != nil {
			label = current
		}
	}
	return object{"planLabel": label, "windows": claudeWindows(body)}, nil
}
