package backend

import (
	"context"
	"encoding/json"
	"errors"
	"math"
	"strings"
	"testing"
)

func TestComputerBrowserRequestAndChoices(t *testing.T) {
	var s browserSnapshot
	if err := json.Unmarshal([]byte(`{"page":{"url":"https://example.test/path?token=private#fragment","title":"VALUE+1"},"outline":"Value+1 here","refs":[{"ref":"opaque-1","name":" Name ","actions":["type"]},{"ref":"opaque-2","name":"Name","actions":["type"],"visibility":"offscreen"},{"ref":"opaque-3","name":"Name","actions":["type"],"states":{"disabled":true}},{"ref":"opaque-4","actions":["scroll"]},{"ref":"opaque-5","actions":["click"],"name":"Value+1"}]}`), &s); err != nil {
		t.Fatal(err)
	}
	request := browserRequest{Goal: "Set Value+1", URL: s.Page.URL, Values: map[string]string{"name": "Value+1"}}
	if reason := request.validate(); reason != "" {
		t.Fatal(reason)
	}
	d := newBrowserDecisions(request)
	fp := s.fingerprint()
	choices := d.choices(&s, fp)
	if len(choices) != 7 || choices[0].ref != "opaque-1" || choices[1].delta != 600 || choices[2].delta != -600 || choices[1].ref != "opaque-4" || choices[3].action != "click" {
		t.Fatalf("unexpected choices %+v", choices)
	}
	call := d.decision(&s, choices, 0, 5)
	questions, _ := json.Marshal(call.questions)
	for _, bad := range []string{"opaque", "value+1", "token=", "fragment"} {
		if strings.Contains(strings.ToLower(string(call.state)+string(questions)), bad) {
			t.Fatal("private input in evaluation state")
		}
	}
	d.clicked[choices[3].key] = true
	d.typed["name"] = true
	s.Refs[0].ID = "new"
	if s.fingerprint() != fp {
		t.Fatal("handle churn counted as progress")
	}
	reduced := d.choices(&s, fp)
	if len(reduced) != 6 || reduced[2].ID != "needs_input" {
		t.Fatal("repeated action allowed")
	}
	s.Refs[1].Visibility = ""
	delete(d.typed, "name")
	if d.choices(&s, fp)[0].action == "type" {
		t.Fatal("ambiguous field selected")
	}
	for _, raw := range []string{`{"url":"https://u:p@example.test","goal":"test"}`, `{"url":"file:///tmp","goal":"test"}`, `{"url":"https://example.test","goal":"test","values":{"Field":"a"," field ":"b"}}`, `{"url":"https://example.test","goal":"test","verify":{}}`, `{"url":"https://example.test","goal":"test","timeoutMs":120001}`, `{"url":"https://example.test","goal":"test","maxActions":0}`} {
		var r browserRequest
		if json.Unmarshal([]byte(raw), &r) != nil || r.validate() == "" {
			t.Fatal("invalid request accepted")
		}
	}
}

func TestComputerBrowserRejectsUncalibratedChoices(t *testing.T) {
	choices := []browserChoice{{ID: "done"}, {ID: "abstain"}}
	answer := evalFields{"type": "choice", "choice": "done", "confidence": 0.65, "probabilities": evalFields{"done": 0.5, "abstain": 0.5}}
	if selectBrowserChoice(answer, choices) == nil {
		t.Fatal("valid decision rejected")
	}
	for _, bad := range []evalFields{{"done": 1.0}, {"done": 0.4, "abstain": 0.6}, {"done": 0.9, "abstain": 0.9}, {"done": 0.9, "other": 0.1}, {"done": math.NaN(), "abstain": 0.0}} {
		answer["probabilities"] = bad
		if selectBrowserChoice(answer, choices) != nil {
			t.Fatal("bad distribution")
		}
	}
	answer["probabilities"] = evalFields{"done": 1.0, "abstain": 0.0}
	answer["confidence"] = 0.64
	if selectBrowserChoice(answer, choices) != nil {
		t.Fatal("low confidence")
	}
}

func browserFixtureReply(data string) json.RawMessage {
	raw, _ := json.Marshal(evalFields{"content": []evalFields{{"text": `{"structuredContent":` + data + `}`}}})
	return raw
}

// Script the kernel protocol in memory without executing JavaScript, starting
// a browser or contacting an evaluation provider.
func TestComputerBrowserRun(t *testing.T) {
	for _, tc := range []struct{ mode, status, reason string }{
		{"complete", "verified", "conditions_met"}, {"mismatch", "not_verified", "conditions_not_met"}, {"cleanup", "stopped", "browser_cleanup_incomplete"}, {"lost", "stopped", "action_result_uncertain"}, {"cancel", "cancelled", "action_may_have_completed"}, {"refused", "stopped", "browser_action_refused"}, {"ambiguous", "needs_parent", "browser_window_ambiguous"}, {"abstain", "needs_parent", "jev_abstained"}, {"stuck", "stopped", "no_progress"}, {"budget", "stopped", "action_budget_exhausted"}, {"failed", "stopped", "evaluation_failed"},
	} {
		t.Run(tc.mode, func(t *testing.T) {
			generation := make(chan struct{})
			fragment := "/done"
			request := browserRequest{Goal: "Enter the supplied value", URL: "https://example.test", Values: map[string]string{"Name": "Private+1"}, Verify: &browserVerification{URLContains: &fragment, TextContains: []string{"saved"}, Fields: map[string]string{"Name": "Private+1"}}}
			if tc.mode == "budget" {
				n := uint8(1)
				request.MaxActions = &n
			}
			writes, reads, ended, decisions := 0, 0, 0, 0
			session := ""
			tool := func(ctx context.Context, name string, args evalFields, timeout uint64) (json.RawMessage, error) {
				if timeout < 1 || timeout > 30000 {
					t.Fatal("tool timeout")
				}
				if name == "start_session" {
					session = args["session"].(string)
				}
				if !strings.HasPrefix(session, "goddard-jev-") || name != "list_windows" && args["session"] != session {
					t.Fatal("session changed")
				}
				payload := "{}"
				switch name {
				case "start_session":
				case "browser_prepare":
					if args["profile"].(evalFields)["mode"] != "isolated_new" {
						t.Fatal("shared profile")
					}
					payload = `{"prepared_pid":42}`
				case "list_windows":
					payload = `{"windows":[{"pid":42,"window_id":8589934593}]}`
					if tc.mode == "ambiguous" {
						payload = `{"windows":[{"pid":42,"window_id":1},{"pid":42,"window_id":2}]}`
					}
				case "get_browser_state":
					if args["pid"] != nil {
						if args["window_id"] != uint64(8589934593) {
							t.Fatal("wrong window")
						}
						payload = `{"target_id":"target","tabs":[{"active":true,"tab_id":"tab"}]}`
					} else {
						if args["target_id"] != "target" || args["tab_id"] != "tab" || args["include_screenshot"] != false || args["snapshot_format"] != "semantic_v2" {
							t.Fatal("wrong observation")
						}
						reads++
						payload = `{"status":"ok","refs":[{"ref":"only-current","name":"Name","actions":["type"]}]}`
						if writes > 0 {
							payload = `{"status":"ok","outline":"SAVED Private+1","page":{"url":"https://example.test/done?token=fixture"},"refs":[{"name":" NAME ","value":"Private+1"}]}`
							if tc.mode == "mismatch" {
								payload = `{"status":"ok","outline":"SAVED"}`
							}
						}
					}
				case "browser_navigate":
					if args["url"] != request.URL {
						t.Fatal("wrong URL")
					}
				case "browser_type":
					writes++
					if args["text"] != "Private+1" || args["ref"] != "only-current" || args["replace"] != true || args["mode"] != "insert_text" {
						t.Fatal("wrong mutation")
					}
					switch tc.mode {
					case "lost":
						return nil, errors.New("lost")
					case "cancel":
						close(generation)
					case "refused":
						payload = `{"status":"refused"}`
					}
				case "end_session":
					ended++
					if tc.mode == "cleanup" {
						return nil, errors.New("cleanup failed")
					}
				default:
					t.Fatal("unexpected tool", name)
				}
				return browserFixtureReply(payload), nil
			}
			evaluate := func(ctx context.Context, c evalCall) (*evaluation, error) {
				decisions++
				if c.feature != "computer-use" || c.seconds > 5 || strings.Contains(string(c.state), "Private+1") || strings.Contains(string(c.state), "only-current") {
					t.Fatal("unsafe decision")
				}
				if tc.mode == "failed" {
					return nil, errors.New("offline")
				}
				choice := "candidate_001"
				if writes > 0 {
					choice = "done"
				}
				if tc.mode == "abstain" {
					choice = "abstain"
				}
				if tc.mode == "stuck" {
					choice = "reobserve"
				}
				p := evalFields{}
				for id := range c.questions["action"]["criteria"].(evalFields) {
					p[id] = 0.0
				}
				p[choice] = 1.0
				return &evaluation{Answers: evalItems{"action": {"type": "choice", "choice": choice, "confidence": 0.9, "probabilities": p}}}, nil
			}
			result := runBrowser(t.Context(), request, generation, tool, evaluate)
			raw, _ := json.Marshal(result)
			if result["status"] != tc.status || result["reason"] != tc.reason || strings.Contains(string(raw), "Private+1") || strings.Contains(string(raw), "token=") {
				t.Fatalf("unexpected outcome %v %v", result["status"], result["reason"])
			}
			if writes > 1 || tc.mode == "cancel" && ended != 0 || tc.mode != "cancel" && ended != 1 || tc.mode == "stuck" && decisions != 3 || tc.mode == "complete" && reads != 2 {
				t.Fatalf("writes %d cleanup %d decisions %d reads %d", writes, ended, decisions, reads)
			}
		})
	}
}

func TestComputerBrowserRedactionIsSinglePass(t *testing.T) {
	r := browserRequest{Values: map[string]string{"a": "a", "b": "e", "c": "a.e", "d": "u", "e": "s"}}
	if got := r.redactor()("A.e E"); got != "[supplied value] [supplied value]" {
		t.Fatal("overlapping input was not redacted once")
	}
}
