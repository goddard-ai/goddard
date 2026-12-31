package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net/http"
	"net/url"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

const gatewayModel = "typesafe-ai/jev"
const maxEvalBytes = 2 << 20
const defaultEvalSeconds = 5

var errNoEval = errors.New("no evaluation backend is configured")

type evalCall struct {
	state     json.RawMessage
	questions evalItems
	seconds   uint64
	feature   string
}

func (b *CandidateSettingsBackend) evalConfig(ctx context.Context, staged json.RawMessage) (storage.EvaluationConfig, error) {
	if b.Read == nil {
		return storage.EvaluationConfig{}, errNoEval
	}
	raw, err := b.Read()
	if err != nil {
		return storage.EvaluationConfig{}, err
	}
	return b.resolveEvalConfig(ctx, raw, staged)
}
func (b *CandidateSettingsBackend) resolveEvalConfig(ctx context.Context, raw, staged json.RawMessage) (storage.EvaluationConfig, error) {
	cfg, err := storage.ResolveEvaluation(ctx, raw, staged, b.InferenceSecrets)
	if err != nil {
		return cfg, err
	}
	if staged == nil && (strings.TrimSpace(cfg.Credential) == "" || cfg.Provider == "openRouter" || cfg.Provider == "cloudflare" && strings.TrimSpace(cfg.Account) == "") {
		return cfg, errNoEval
	}
	return cfg, nil
}

func (b *CandidateSettingsBackend) evaluate(ctx context.Context, raw json.RawMessage, probe bool) (json.RawMessage, error) {
	call := evalCall{seconds: defaultEvalSeconds, feature: "evaluate"}
	var staged json.RawMessage
	if probe {
		fields, err := exactObject(raw, "type", "settings")
		if err != nil {
			return nil, err
		}
		staged = fields["settings"]
		if len(staged) == 0 || string(staged) == "null" {
			return nil, errors.New("missing evaluation settings")
		}
		call.state = json.RawMessage(`{"task":"connection-check"}`)
		call.questions = evalItems{"connection": {"type": "noul", "instructions": "Is this a connection check?"}}
	} else {
		fields, err := exactObject(raw, "type", "state", "questions", "feature", "timeoutSecs")
		if err != nil {
			return nil, err
		}
		call.state = fields["state"]
		if call.state == nil {
			return nil, errors.New("missing evaluation state")
		}
		call.questions, err = evalQuestions(fields["questions"])
		if err != nil {
			return nil, err
		}
		if v := fields["feature"]; v != nil && json.Unmarshal(v, &call.feature) != nil {
			return nil, errors.New("invalid evaluation feature")
		}
		if v := fields["timeoutSecs"]; v != nil && json.Unmarshal(v, &call.seconds) != nil {
			return nil, errors.New("invalid evaluation timeout")
		}
	}
	cfg, err := b.evalConfig(ctx, staged)
	if err != nil {
		return nil, err
	}
	result, err := b.evaluateConfigured(ctx, cfg, call, probe)
	if err != nil {
		return nil, err
	}
	return json.Marshal(evalFields{"status": "ok", "payload": evalFields{"type": "evaluation", "evaluation": result}})
}

func (b *CandidateSettingsBackend) evaluateConfigured(ctx context.Context, cfg storage.EvaluationConfig, call evalCall, probe bool) (*evaluation, error) {
	started := time.Now()
	result, err := b.runEvaluation(ctx, cfg, call)
	if !probe {
		record := evalFields{"ts": time.Now().Unix(), "feature": call.feature, "backend": cfg.Provider, "latencyMs": time.Since(started).Milliseconds(), "state": call.state, "questions": call.questions}
		if err != nil {
			record["error"] = err.Error()
		} else {
			record["model"] = result.Model
			record["usage"] = result.Usage
			record["answers"] = result.Answers
		}
		b.logDecision(record)
	}
	return result, err
}

func (c evalCall) request(ctx context.Context, cfg storage.EvaluationConfig) (*http.Request, error) {
	var endpoint string
	headers := http.Header{}
	body := evalFields{"state": c.state, "questions": c.questions}
	switch cfg.Provider {
	case "typeSafe":
		if cfg.Credential == "" {
			return nil, errors.New("TypeSafe API key is not configured")
		}
		endpoint = "https://api.typesafe.ai/v1/systemone"
		body["model"] = "jev-latest"
	case "vercelGateway":
		if cfg.Credential == "" {
			return nil, errors.New("Vercel AI Gateway credential is not configured")
		}
		endpoint = "https://ai-gateway.vercel.sh/v4/ai/evaluation-model"
		headers.Set("ai-gateway-protocol-version", "0.0.1")
		headers.Set("ai-evaluation-model-specification-version", "4")
		headers.Set("ai-model-id", gatewayModel)
		if cfg.Team != "" {
			headers.Set("x-vercel-ai-gateway-team", cfg.Team)
		}
		questions := maps.Clone(c.questions)
		for name, q := range questions {
			if q["type"] == "noul" {
				questions[name] = maps.Clone(q)
				questions[name]["type"] = "boolean"
			}
		}
		body["questions"] = questions
	case "cloudflare":
		if cfg.Account == "" {
			return nil, errors.New("Cloudflare account id is not configured")
		}
		if cfg.Credential == "" {
			return nil, errors.New("Cloudflare API token is not configured")
		}
		endpoint = "https://api.cloudflare.com/client/v4/accounts/" + url.PathEscape(cfg.Account) + "/ai/run"
		body = evalFields{"model": "typesafe/jev", "input": body}
	case "openRouter":
		return nil, errors.New("OpenRouter does not answer evaluation calls")
	default:
		return nil, errNoEval
	}
	data, err := json.Marshal(body)
	if err != nil {
		return nil, errors.New("invalid evaluation request")
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(data))
	if err != nil {
		return nil, errors.New("invalid evaluation endpoint")
	}
	headers.Set("Authorization", "Bearer "+cfg.Credential)
	headers.Set("Content-Type", "application/json")
	headers.Set("Accept", "application/json")
	req.Header = headers
	return req, nil
}

type evalStatus int

func (s evalStatus) Error() string { return fmt.Sprintf("evaluation backend answered HTTP %d", s) }

func (b *CandidateSettingsBackend) runEvaluation(ctx context.Context, cfg storage.EvaluationConfig, call evalCall) (*evaluation, error) {
	if call.seconds > uint64((1<<63-1)/time.Second) {
		return nil, errors.New("evaluation timeout is too large")
	}
	deadline := time.Now().Add(time.Duration(call.seconds) * time.Second)
	result, err := b.evalOnce(ctx, cfg, call)
	const backoff = 250 * time.Millisecond
	if call.feature != "provider-switch" || err != evalStatus(503) || time.Until(deadline) <= backoff {
		return result, err
	}
	select {
	case <-ctx.Done():
		return nil, ctx.Err()
	case <-time.After(backoff):
	}
	remaining := time.Until(deadline) / time.Second
	if remaining < 1 {
		return nil, err
	}
	call.seconds = uint64(remaining)
	return b.evalOnce(ctx, cfg, call)
}

func (b *CandidateSettingsBackend) evalOnce(ctx context.Context, cfg storage.EvaluationConfig, call evalCall) (*evaluation, error) {
	ctx, cancel := context.WithTimeout(ctx, time.Duration(call.seconds)*time.Second)
	defer cancel()
	req, err := call.request(ctx, cfg)
	if err != nil {
		return nil, err
	}
	client := http.Client{Transport: b.evalTransport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	// Never include a provider response body, URL, or transport error in the log.
	failure := func() error {
		if ctx.Err() == context.DeadlineExceeded {
			return fmt.Errorf("evaluation request timed out after %d seconds", call.seconds)
		}
		if ctx.Err() != nil {
			return ctx.Err()
		}
		return errors.New("evaluation request failed")
	}
	started := time.Now()
	resp, err := client.Do(req)
	if err != nil {
		return nil, failure()
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, evalStatus(resp.StatusCode)
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, maxEvalBytes+1))
	elapsed := time.Since(started)
	if err != nil {
		return nil, failure()
	}
	if len(raw) > maxEvalBytes {
		return nil, fmt.Errorf("evaluation response exceeded %d bytes", maxEvalBytes)
	}
	result, err := decodeEvaluation(raw, cfg.Provider == "vercelGateway")
	if err != nil {
		return nil, err
	}
	result.Latency = elapsed.Milliseconds()
	return result, nil
}

// InstructionCandidate asks Jev only when the deterministic hint missed.
// A positive answer creates a review candidate, never an active instruction.
func (b *CandidateSettingsBackend) InstructionCandidate(ctx context.Context, prompt string) bool {
	cfg, err := b.evalConfig(ctx, nil)
	if err != nil {
		return false
	}
	state, _ := json.Marshal(map[string]string{"humanMessage": prompt})
	call := evalCall{feature: "boss-instruction-pins", seconds: defaultEvalSeconds, state: state, questions: evalItems{"pin": {"type": "noul", "instructions": "Does the human message directly impose an ongoing user obligation or restriction that must remain visible over multiple future turns or a session rotation? Consider temporary holds and instructions with release conditions. Ordinary one-off tasks, questions, quoted material, pasted code, and annotations quoting someone else's proposal are not obligations. Only propose a review candidate; never infer that its condition is already satisfied."}}}
	result, err := b.evaluateConfigured(ctx, cfg, call, false)
	if err != nil {
		return false
	}
	answer := result.Answers["pin"]
	score, ok := answer["noul"].(float64)
	return ok && answer["type"] == "noul" && score >= 0.85 && score <= 1
}
