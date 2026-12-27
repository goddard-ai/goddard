package usage

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

type PlanError struct {
	Key  string            `json:"key"`
	Args map[string]string `json:"args,omitempty"`
}

func (e *PlanError) Error() string { return localization.Render(e.Key, e.Args) }
func planError(key string, args ...string) *PlanError {
	values := map[string]string{}
	for i := 0; i < len(args); i += 2 {
		values[args[i]] = args[i+1]
	}
	return &PlanError{Key: "usage_error." + key, Args: values}
}

func planErrorDetail(body object) string {
	for _, value := range []string{str(nested(body, "error"), "message"), str(body, "message"), str(body, "error")} {
		if text := []rune(strings.TrimSpace(value)); len(text) > 0 {
			return string(text[:min(len(text), 200)])
		}
	}
	return ""
}

func planHTTPError(status int, body object) error {
	code := strconv.Itoa(status)
	if detail := planErrorDetail(body); detail != "" {
		return planError("http_status_detail", "status", code, "detail", detail)
	}
	return planError("http_status", "status", code)
}

// Never forward account credentials to a redirected endpoint or include the
// request headers, URL, or payload in a transport error.
func requestPlan(ctx context.Context, url string, headers http.Header, payload []byte) (int, object, error) {
	method := http.MethodGet
	if payload != nil {
		method = http.MethodPost
	}
	req, err := http.NewRequestWithContext(ctx, method, url, bytes.NewReader(payload))
	if err != nil {
		return 0, nil, planError("curl_failed", "error", "invalid usage endpoint")
	}
	req.Header = headers.Clone()
	if payload != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	client := http.Client{Timeout: 15 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	res, err := client.Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return 0, nil, ctx.Err()
		}
		return 0, nil, planError("curl_failed", "error", "usage request failed")
	}
	defer res.Body.Close()
	const limit = 8 << 20
	raw, err := io.ReadAll(io.LimitReader(res.Body, limit+1))
	if err != nil || len(raw) > limit {
		return 0, nil, planError("invalid_json")
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	var value any
	if !json.Valid(raw) || decoder.Decode(&value) != nil {
		if res.StatusCode == 200 {
			return 0, nil, planError("invalid_json")
		}
		return res.StatusCode, nil, nil
	}
	body, _ := value.(object)
	return res.StatusCode, body, nil
}
