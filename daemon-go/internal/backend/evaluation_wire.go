package backend

import (
	"encoding/json"
	"errors"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

type evalFields = map[string]any
type evalItems = map[string]evalFields

// Keep only the fields carried by each protocol variant. Choice criteria
// allow a null description, while noul criteria require strings.
func evalQuestions(raw json.RawMessage) (evalItems, error) {
	invalid := errors.New("invalid evaluation questions")
	var values evalItems
	if json.Unmarshal(raw, &values) != nil || values == nil {
		return nil, invalid
	}
	for name, q := range values {
		instructions, ok := q["instructions"].(string)
		if !ok {
			return nil, invalid
		}
		item := evalFields{"type": q["type"], "instructions": instructions}
		switch q["type"] {
		case "noul", "choice":
			if q["type"] == "noul" && q["criteria"] == nil {
				break
			}
			criteria, ok := q["criteria"].(evalFields)
			if !ok {
				return nil, invalid
			}
			for _, v := range criteria {
				if _, ok := v.(string); !ok && !(v == nil && q["type"] == "choice") {
					return nil, invalid
				}
			}
			item["criteria"] = criteria
		case "score":
			criteria, ok := q["criteria"].([]any)
			if !ok {
				return nil, invalid
			}
			for _, v := range criteria {
				if _, ok := v.(string); !ok {
					return nil, invalid
				}
			}
			item["criteria"] = criteria
		default:
			return nil, invalid
		}
		values[name] = item
	}
	return values, nil
}

type evaluation struct {
	Model    string          `json:"model"`
	Answers  evalItems       `json:"answers"`
	Usage    evalTokenUsage  `json:"usage"`
	Latency  int64           `json:"latencyMs"`
	Metadata json.RawMessage `json:"providerMetadata,omitempty"`
}

func evalAnswer(a evalFields, vercel bool) (evalFields, bool) {
	out := evalFields{"type": a["type"]}
	switch a["type"] {
	case "boolean":
		v, ok := a["probability"].(float64)
		return evalFields{"type": "noul", "noul": v}, ok && vercel
	case "noul":
		v, ok := a["noul"].(float64)
		out["noul"] = v
		return out, ok
	case "score":
		score, ok := a["score"].(float64)
		if !ok {
			return nil, false
		}
		out["score"] = score
		legend := evalFields{}
		if value, present := a["legend"]; present {
			legend, ok = value.(evalFields)
			if !ok {
				return nil, false
			}
			for _, label := range legend {
				if _, ok := label.(string); !ok {
					return nil, false
				}
			}
		}
		out["legend"] = legend
	case "choice":
		choice, ok := a["choice"].(string)
		if !ok {
			return nil, false
		}
		out["choice"] = choice
	default:
		return nil, false
	}
	if a["confidence"] != nil {
		confidence, ok := a["confidence"].(float64)
		if !ok {
			return nil, false
		}
		out["confidence"] = confidence
	}
	probs, ok := a["probabilities"].(evalFields)
	if !ok {
		return nil, false
	}
	for _, p := range probs {
		if _, ok := p.(float64); !ok {
			return nil, false
		}
	}
	out["probabilities"] = probs
	return out, true
}

func decodeEvaluation(raw []byte, vercel bool) (*evaluation, error) {
	invalid := errors.New("invalid evaluation answer envelope")
	if !utf8.Valid(raw) || !wirejson.ValidSurrogates(raw) || !json.Valid(raw) {
		return nil, errors.New("evaluation backend returned invalid JSON")
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil {
		return nil, invalid
	}
	if result, ok := fields["result"]; ok {
		fields = nil
		if json.Unmarshal(result, &fields) != nil {
			return nil, invalid
		}
	}
	var out evaluation
	if meta := fields["providerMetadata"]; string(meta) != "null" {
		out.Metadata = meta
	}
	if fields["model"] == nil && vercel {
		var meta struct {
			Gateway struct {
				Routing struct{ CanonicalSlug *string }
			}
		}
		out.Model = gatewayModel
		if json.Unmarshal(out.Metadata, &meta) == nil && meta.Gateway.Routing.CanonicalSlug != nil {
			out.Model = *meta.Gateway.Routing.CanonicalSlug
		}
	} else if string(fields["model"]) == "null" || json.Unmarshal(fields["model"], &out.Model) != nil {
		return nil, invalid
	}
	if usage, ok := fields["usage"]; ok && (string(usage) == "null" || json.Unmarshal(usage, &out.Usage) != nil) {
		return nil, invalid
	}
	var latency uint64
	if value, ok := fields["latencyMs"]; ok && (string(value) == "null" || json.Unmarshal(value, &latency) != nil) {
		return nil, invalid
	}
	if json.Unmarshal(fields["answers"], &out.Answers) != nil || out.Answers == nil {
		return nil, invalid
	}
	for name, a := range out.Answers {
		answer, ok := evalAnswer(a, vercel)
		if !ok {
			return nil, invalid
		}
		out.Answers[name] = answer
	}
	return &out, nil
}
