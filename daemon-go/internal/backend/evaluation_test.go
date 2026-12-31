package backend

import (
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type evalTransportFunc func(*http.Request) (*http.Response, error)

func (f evalTransportFunc) RoundTrip(req *http.Request) (*http.Response, error) { return f(req) }
func evalReply(status int, data string) (*http.Response, error) {
	return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(data))}, nil
}

func evaluationFixture(t *testing.T, doc string) *CandidateSettingsBackend {
	t.Helper()
	secrets := storage.NewFileOnlySecretStore(t.TempDir())
	for _, name := range []string{"typesafe", "vercel", "cloudflare"} {
		if err := secrets.Store(t.Context(), "inference."+name, "fixture-"+name); err != nil {
			t.Fatal("store fixture")
		}
	}
	return &CandidateSettingsBackend{InferenceSecrets: secrets, EvalLogPath: filepath.Join(t.TempDir(), "log"), Read: func() ([]byte, error) { return []byte(doc), nil }, evalTransport: evalTransportFunc(func(*http.Request) (*http.Response, error) { return nil, errors.New("unexpected provider call") })}
}

func TestEvaluationProviders(t *testing.T) {
	for _, provider := range []string{"typeSafe", "vercelGateway", "cloudflare"} {
		t.Run(provider, func(t *testing.T) {
			b := evaluationFixture(t, `{"eval":{"backend":"`+provider+`"},"inference":{"vercelGateway":{"config":{"team_id":"group"}},"cloudflare":{"config":{"account_id":"account"}}}}`)
			b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
				var body evalFields
				if req.Method != "POST" || req.URL.Scheme != "https" || json.NewDecoder(req.Body).Decode(&body) != nil {
					t.Fatal("bad request")
				}
				want := "noul"
				reply := `{"model":"jev","answers":{"q":{"type":"noul","noul":0.8}},"usage":{"input_tokens":4,"output_tokens":1}}`
				switch provider {
				case "typeSafe":
					if req.URL.Host != "api.typesafe.ai" || body["model"] != "jev-latest" || req.Header.Get("Authorization") != "Bearer fixture-typesafe" {
						t.Fatal("TypeSafe request")
					}
				case "cloudflare":
					if req.URL.Path != "/client/v4/accounts/account/ai/run" || body["model"] != "typesafe/jev" || req.Header.Get("Authorization") != "Bearer fixture-cloudflare" {
						t.Fatal("Cloudflare request")
					}
					body = body["input"].(evalFields)
					reply = `{"result":` + reply + `}`
				case "vercelGateway":
					if req.Header.Get("ai-model-id") != gatewayModel || req.Header.Get("ai-evaluation-model-specification-version") != "4" || req.Header.Get("x-vercel-ai-gateway-team") != "group" || req.Header.Get("Authorization") != "Bearer fixture-vercel" {
						t.Fatal("Vercel request")
					}
					want = "boolean"
					reply = `{"providerMetadata":{"gateway":{"routing":{"canonicalSlug":"jev"}}},"answers":{"q":{"type":"boolean","probability":0.8}},"usage":{"inputTokens":4,"outputTokens":1}}`
				}
				if body["questions"].(evalFields)["q"].(evalFields)["type"] != want {
					t.Fatal("incorrect question mapping")
				}
				return evalReply(200, reply)
			})
			req := transport.Request{Command: json.RawMessage(`{"type":"evaluate","state":{"task":"example"},"questions":{"q":{"type":"noul","instructions":"check"}},"feature":"example"}`)}
			raw, err := b.Handle(t.Context(), req, "")
			var result struct {
				Payload struct {
					Type       string
					Evaluation evaluation
				}
			}
			if err != nil || json.Unmarshal(raw, &result) != nil || result.Payload.Type != "evaluation" {
				t.Fatal("evaluation failed", err)
			}
			e := result.Payload.Evaluation
			if e.Model != "jev" || e.Answers["q"]["noul"] != 0.8 || e.Usage.InputTokens != 4 {
				t.Fatal("invalid answer")
			}
			data, err := os.ReadFile(b.EvalLogPath)
			if err != nil || strings.Contains(string(data), "fixture-") || strings.Contains(string(data), "boolean") || readEvalUsage(b.EvalLogPath).Features["example"].OutputTokens != 1 {
				t.Fatal("invalid decision log")
			}
		})
	}
}

func TestEvaluationProbe(t *testing.T) {
	b := evaluationFixture(t, `{}`)
	for _, key := range []string{"staged", " "} {
		b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
			want := key
			if key == " " {
				want = "fixture-typesafe"
			}
			body, _ := io.ReadAll(req.Body)
			if req.Header.Get("Authorization") != "Bearer "+want || !strings.Contains(string(body), "connection-check") {
				t.Fatal("probe settings")
			}
			return evalReply(200, `{"model":"test","answers":{}}`)
		})
		if _, err := b.evaluate(t.Context(), json.RawMessage(`{"type":"testEvalConnection","settings":{"typesafeApiKey":"`+key+`"}}`), true); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := os.Stat(b.EvalLogPath); !os.IsNotExist(err) {
		t.Fatal("probe wrote decision log")
	}
}

func TestEvaluationFailures(t *testing.T) {
	for _, tc := range []struct {
		feature          string
		status, attempts int
		body             string
	}{
		{"provider-switch", 503, 2, "private"}, {"other", 503, 1, "private"}, {"provider-switch", 429, 1, "private"}, {"other", 200, 1, strings.Repeat("x", maxEvalBytes+1)}, {"other", 200, 1, `{"model":"test","answers":{"q":{"type":"score"}}}`}, {"other", 0, 1, "private"},
	} {
		b := evaluationFixture(t, `{"eval":{}}`)
		attempts := 0
		b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
			attempts++
			if tc.status == 0 {
				return nil, errors.New("private")
			}
			return evalReply(tc.status, tc.body)
		})
		_, err := b.evaluate(t.Context(), json.RawMessage(`{"type":"evaluate","state":{},"questions":{},"feature":"`+tc.feature+`"}`), false)
		if err == nil || attempts != tc.attempts || strings.Contains(err.Error(), "private") {
			t.Fatal("wrong failure handling", tc.status)
		}
		data, err := os.ReadFile(b.EvalLogPath)
		if err != nil || strings.Contains(string(data), "private") || !strings.Contains(string(data), `"error"`) {
			t.Fatal("invalid logged failure")
		}
	}
}

func TestEvaluationInstructionCandidate(t *testing.T) {
	b := evaluationFixture(t, `{"eval":{"backend":"typeSafe"}}`)
	for _, value := range []string{"0.84", "0.85", "1.0"} {
		b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
			var body struct {
				State     struct{ HumanMessage string }
				Questions evalItems
			}
			if json.NewDecoder(req.Body).Decode(&body) != nil || body.State.HumanMessage != "fixture" || body.Questions["pin"]["type"] != "noul" {
				t.Fatal("wrong instruction question")
			}
			return evalReply(200, `{"model":"jev","answers":{"pin":{"type":"noul","noul":`+value+`}},"usage":{"input_tokens":4,"output_tokens":1}}`)
		})
		if b.InstructionCandidate(t.Context(), "fixture") != (value != "0.84") {
			t.Fatal(value)
		}
	}
	data, err := os.ReadFile(b.EvalLogPath)
	if err != nil || strings.Count(string(data), "boss-instruction-pins") != 3 {
		t.Fatal("missing evaluation feature", err)
	}
}
