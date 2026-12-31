package providers

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func DeepSeekPort(line string) string {
	text, ok := strings.CutPrefix(strings.TrimSpace(line), "dsh web: ")
	if !ok {
		return ""
	}
	u, err := url.Parse(text)
	if err != nil || u.Scheme != "http" || u.Hostname() != "127.0.0.1" {
		return ""
	}
	port := u.Port()
	n, err := strconv.ParseUint(port, 10, 16)
	if err != nil || n == 0 {
		return ""
	}
	return port
}

func DeepSeekPost(ctx context.Context, client *http.Client, port, method string, body []byte) (json.RawMessage, bool) {
	callCtx, stop := context.WithTimeout(ctx, 30*time.Second)
	defer stop()
	req, err := http.NewRequestWithContext(callCtx, "POST", "http://127.0.0.1:"+port+"/api/"+method, bytes.NewReader(body))
	if err != nil {
		return nil, false
	}
	req.Header.Set("Content-Type", "application/json")
	response, err := client.Do(req)
	if err != nil {
		return nil, false
	}
	defer response.Body.Close()
	if response.StatusCode < 200 || response.StatusCode >= 300 {
		return nil, false
	}
	limit := int64(4 << 20)
	if method == "session.history" {
		limit = 64 << 20
	}
	raw, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
	if err != nil || int64(len(raw)) > limit || !ValidCatalogJSON(raw) {
		return nil, false
	}
	return raw, true
}

func DeepSeekRPC(ctx context.Context, client *http.Client, port, method string, payload map[string]any) (json.RawMessage, bool) {
	id, err := wireuuid.New()
	if err != nil {
		return nil, false
	}
	id = "waku-" + id
	body, err := json.Marshal(map[string]any{"type": "client-request", "rpcId": id, "method": method, "payload": payload})
	if err != nil {
		return nil, false
	}
	raw, ok := DeepSeekPost(ctx, client, port, method, body)
	if !ok {
		return nil, false
	}
	var envelope struct {
		Type   string `json:"type"`
		ID     string `json:"rpcId"`
		Result struct {
			OK    bool            `json:"ok"`
			Value json.RawMessage `json:"value"`
		} `json:"result"`
	}
	if json.Unmarshal(raw, &envelope) != nil || envelope.Type != "server-response" || envelope.ID != id || !envelope.Result.OK {
		return nil, false
	}
	if len(envelope.Result.Value) == 0 {
		return json.RawMessage("null"), true
	}
	return envelope.Result.Value, true
}
