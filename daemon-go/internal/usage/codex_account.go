package usage

import (
	"context"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"

	"github.com/pelletier/go-toml/v2"
)

type codexAccount struct {
	base    string
	headers http.Header
}

func readCodexAccount() (*codexAccount, error) {
	home := os.Getenv("CODEX_HOME")
	if home == "" {
		user, err := os.UserHomeDir()
		if err != nil {
			return nil, planError("no_home_directory")
		}
		home = filepath.Join(user, ".codex")
	}
	path := filepath.Join(home, "auth.json")
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, planError("read_file", "path", path)
	}
	var value any
	if json.Unmarshal(raw, &value) != nil {
		return nil, planError("codex_auth_invalid")
	}
	auth, _ := value.(object)
	tokens := nested(auth, "tokens")
	token := str(tokens, "access_token")
	if token == "" {
		return nil, planError("codex_access_token_missing")
	}
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+token)
	headers.Set("User-Agent", "waku")
	headers.Set("Accept", "application/json")
	if account, ok := tokens["account_id"].(string); ok {
		headers.Set("ChatGPT-Account-Id", account)
	}
	base := "https://chatgpt.com/backend-api"
	var config struct {
		Base *string `toml:"chatgpt_base_url"`
	}
	if raw, err := os.ReadFile(filepath.Join(home, "config.toml")); err == nil && toml.Unmarshal(raw, &config) == nil && config.Base != nil {
		base = strings.TrimRight(*config.Base, "/")
		if (strings.HasPrefix(base, "https://chatgpt.com") || strings.HasPrefix(base, "https://chat.openai.com")) && !strings.Contains(base, "/backend-api") {
			base += "/backend-api"
		}
	}
	return &codexAccount{base, headers}, nil
}

func (a *codexAccount) request(ctx context.Context, path string, payload []byte) (object, error) {
	prefix := "/wham/"
	if !strings.Contains(a.base, "/backend-api") {
		if path != "usage" {
			return nil, planError("no_plan_usage", "provider", "Codex")
		}
		prefix = "/api/codex/"
	}
	status, body, err := requestPlan(ctx, a.base+prefix+path, a.headers, payload)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
		return body, nil
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Codex", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
}

func FetchCodexPlan(ctx context.Context) (object, error) {
	account, err := readCodexAccount()
	if err != nil {
		return nil, err
	}
	body, err := account.request(ctx, "usage", nil)
	if err != nil {
		return nil, err
	}
	plan := parseCodexPlan(body)
	if plan == nil {
		return nil, planError("no_rate_limit_windows")
	}
	credits := nested(plan, "resetCredits")
	if n, _ := credits["availableCount"].(uint64); n > 0 {
		if detail, err := account.request(ctx, "rate-limit-reset-credits", nil); err == nil {
			credits["nextExpiresAt"] = earliestResetExpiry(detail)
		}
	}
	return plan, nil
}

func ConsumeCodexResetCredit(ctx context.Context, id string) (string, error) {
	account, err := readCodexAccount()
	if err != nil {
		return "", err
	}
	payload, _ := json.Marshal(map[string]string{"redeem_request_id": id})
	response, err := account.request(ctx, "rate-limit-reset-credits/consume", payload)
	if err != nil {
		return "", err
	}
	outcome := map[string]string{"reset": "reset", "nothing_to_reset": "nothingToReset", "no_credit": "noCredit", "already_redeemed": "alreadyRedeemed"}[str(response, "code")]
	if outcome == "" {
		return "", planError("invalid_json")
	}
	return outcome, nil
}
