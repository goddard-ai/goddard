package backend

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// Keep the classifier prompt and labels identical to waku-daemon/src/routing.rs.
const classInstructions = "Which model tier is needed to make reliable progress on this request? Medium is the user's normal workhorse. Judge the unresolved reasoning, not duration, scope, file count, or implementation volume. Choose hard when more thorough reasoning is likely to materially improve correctness or the chosen approach beyond what the workhorse would reliably produce: distinguishing competing plausible explanations, reconciling subtle interacting constraints, or deriving consequences through several dependent deductions. An important reasoning bottleneck can justify hard even when most subsequent work is ordinary implementation. Missing information, unfamiliar code, high stakes, and requests to investigate or plan do not by themselves establish hard; ordinary inspection and established methods may suffice. An established approach usually calls for medium, even with extensive implementation. Implementation can still require hard if important reasoning remains unresolved. Choose easy for mechanical work with an obvious approach and little judgment. Do not assume hidden complexity. When evidence is insufficient, choose medium."

func routingQuestions() evalItems {
	return evalItems{"class": {"type": "choice", "instructions": classInstructions, "criteria": map[string]string{"easy": "clearly mechanical, low-risk work with little judgment", "medium": "the workhorse can reliably resolve the remaining decisions using ordinary analysis, inspection, and established methods", "hard": "a substantial unresolved reasoning bottleneck where deeper analysis is likely to materially improve correctness or the approach beyond the workhorse"}}}
}

type routeCandidate struct {
	Provider string   `json:"provider"`
	Models   []string `json:"models"`
}

type routeInput struct {
	Prompt     *string              `json:"prompt"`
	Project    *string              `json:"project"`
	Candidates []routeCandidate     `json:"candidates"`
	Last       *storage.RouteTarget `json:"lastUsed"`
}

func normalizeRouteProvider(name *string) bool {
	if *name == "openCode2" {
		*name = "openCode"
	}
	_, _, ok := providers.FallbackCatalog(*name, nil)
	return ok
}

func (r routeInput) eligible(target storage.RouteTarget) (bool, bool) {
	for _, c := range r.Candidates {
		if c.Provider == target.Provider {
			return true, target.Model == nil || len(c.Models) == 0 || slices.Contains(c.Models, *target.Model)
		}
	}
	return false, false
}

func (r routeInput) fallback() storage.RouteTarget {
	if len(r.Candidates) == 0 {
		if r.Last != nil {
			return *r.Last
		}
		return storage.RouteTarget{Provider: "codex"}
	}
	if r.Last != nil {
		if providerOK, modelOK := r.eligible(*r.Last); providerOK {
			if modelOK && r.Last.Model != nil {
				return *r.Last
			}
			return storage.RouteTarget{Provider: r.Last.Provider}
		}
	}
	return storage.RouteTarget{Provider: r.Candidates[0].Provider}
}

func (r routeInput) apply(d *storage.RouteDecision, classes map[string]storage.RouteTarget, answer evalFields) {
	d.Reason = "eval-missing-answer"
	if answer["type"] != "choice" {
		return
	}
	if confidence, ok := answer["confidence"].(float64); ok {
		d.ClassConfidence = &confidence
	}
	choice, _ := answer["choice"].(string)
	class := evalRouteClass(choice)
	if class == "" {
		return
	}
	d.Class = &class
	if d.ClassConfidence != nil && *d.ClassConfidence < 0.55 {
		d.Reason = "low-class-confidence"
		return
	}
	target, ok := classes[class]
	if !ok {
		d.Reason = "class-unmapped"
		return
	}
	d.AppliedClass = &class
	providerOK, modelOK := r.eligible(target)
	switch {
	case !providerOK:
		d.Reason = "class-map+provider-ineligible"
	case !modelOK:
		d.Target = storage.RouteTarget{Provider: target.Provider}
		d.Reason = "class-map+model-ineligible"
	default:
		d.Target = target
		d.Reason = "class-map"
	}
}

func (b *CandidateSettingsBackend) routeTask(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	var input routeInput
	if json.Unmarshal(raw, &input) != nil || input.Prompt == nil || input.Candidates == nil {
		return nil, errors.New("invalid routing request")
	}
	for i := range input.Candidates {
		if !normalizeRouteProvider(&input.Candidates[i].Provider) {
			return nil, errors.New("invalid route candidate")
		}
	}
	if input.Last != nil && !normalizeRouteProvider(&input.Last.Provider) {
		return nil, errors.New("invalid last route")
	}
	var settings []byte
	if b.Read != nil {
		var err error
		settings, err = b.Read()
		if err != nil {
			return nil, err
		}
	}
	d, err := b.decideRoute(ctx, input, settings)
	if err != nil {
		return nil, err
	}
	return json.Marshal(evalFields{"status": "ok", "payload": evalFields{"type": "routeDecision", "decision": d}})
}

func (b *CandidateSettingsBackend) decideRoute(ctx context.Context, input routeInput, settings []byte) (storage.RouteDecision, error) {
	var doc struct {
		Classes json.RawMessage `json:"route_classes"`
	}
	if len(settings) != 0 && json.Unmarshal(settings, &doc) != nil {
		return storage.RouteDecision{}, errors.New("invalid route settings")
	}
	classes, err := storage.DecodeRouteClassSettings(doc.Classes)
	if err != nil {
		return storage.RouteDecision{}, err
	}
	cfg, configErr := b.resolveEvalConfig(ctx, settings, nil)
	started := time.Now()
	record := evalFields{"ts": started.Unix(), "feature": "route"}
	d := storage.RouteDecision{Target: input.fallback()}
	if configErr == nil {
		d.Backend = &cfg.Provider
	}
	switch {
	case len(input.Candidates) == 0:
		d.Reason = "no-candidates"
	case configErr != nil:
		d.Reason = "eval-unconfigured"
	default:
		state, err := json.Marshal(evalFields{"task": input.Prompt, "project": input.Project})
		if err != nil {
			return storage.RouteDecision{}, err
		}
		call := evalCall{state: state, questions: routingQuestions(), seconds: defaultEvalSeconds, feature: "route"}
		record["backend"] = cfg.Provider
		record["state"] = call.state
		record["questions"] = call.questions
		result, err := b.runEvaluation(ctx, cfg, call)
		if err != nil {
			record["error"] = err.Error()
			d.Reason = "eval-failed"
		} else {
			record["latencyMs"] = result.Latency
			record["model"] = result.Model
			record["usage"] = result.Usage
			record["answers"] = result.Answers
			input.apply(&d, classes, result.Answers["class"])
		}
	}
	elapsed := uint64(time.Since(started).Milliseconds())
	d.EvalLatencyMS = &elapsed
	if record["latencyMs"] == nil {
		record["latencyMs"] = elapsed
	}
	record["resolvedProvider"] = d.Target.Provider
	record["reason"] = d.Reason
	for key, v := range map[string]*string{"resolvedModel": d.Target.Model, "resolvedEffort": d.Target.Effort, "class": d.Class, "appliedClass": d.AppliedClass} {
		if v != nil {
			record[key] = *v
		}
	}
	b.logDecision(record)
	return d, nil
}
