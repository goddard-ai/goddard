package backend

import (
	"bufio"
	"encoding/json"
	"errors"
	"os"
	"slices"
	"strings"
)

type evalTokenUsage struct {
	InputTokens  uint64 `json:"inputTokens"`
	OutputTokens uint64 `json:"outputTokens"`
}

func (u *evalTokenUsage) UnmarshalJSON(raw []byte) error {
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(raw, &fields); err != nil {
		return err
	}
	for _, field := range []struct {
		name, alias string
		target      *uint64
	}{
		{"inputTokens", "input_tokens", &u.InputTokens},
		{"outputTokens", "output_tokens", &u.OutputTokens},
	} {
		value, ok := fields[field.name]
		if alias, present := fields[field.alias]; present {
			if ok {
				return errors.New("duplicate eval token count")
			}
			value = alias
		}
		if len(value) != 0 {
			if string(value) == "null" {
				return errors.New("null eval token count")
			}
			if err := json.Unmarshal(value, field.target); err != nil {
				return err
			}
		}
	}
	return nil
}

type evalUsageTotals struct {
	Calls          uint64 `json:"calls"`
	CallsWithUsage uint64 `json:"callsWithUsage"`
	evalTokenUsage
}

func (t *evalUsageTotals) count(usage *evalTokenUsage) {
	t.Calls++
	if usage != nil {
		t.CallsWithUsage++
		t.InputTokens += usage.InputTokens
		t.OutputTokens += usage.OutputTokens
	}
}

type evalUsageStats struct {
	Totals                   evalUsageTotals              `json:"totals"`
	Features                 map[string]evalUsageTotals   `json:"features"`
	RouteClassCounts         map[string]uint64            `json:"routeClassCounts"`
	ProviderRouteClassCounts map[string]map[string]uint64 `json:"providerRouteClassCounts"`
}

func readEvalUsage(path string) evalUsageStats {
	stats := evalUsageStats{
		Features: make(map[string]evalUsageTotals), RouteClassCounts: make(map[string]uint64),
		ProviderRouteClassCounts: make(map[string]map[string]uint64),
	}
	file, err := os.Open(path)
	if err != nil {
		return stats
	}
	defer file.Close()
	reader := bufio.NewReader(file)
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) != 0 {
			stats.record(line)
		}
		if err != nil {
			return stats
		}
	}
}

func (s *evalUsageStats) record(line []byte) {
	var record struct {
		Feature          json.RawMessage `json:"feature"`
		Model            *string         `json:"model"`
		Error            *string         `json:"error"`
		Usage            *evalTokenUsage `json:"usage"`
		Class            string          `json:"class"`
		AppliedClass     *string         `json:"appliedClass"`
		Reason           string          `json:"reason"`
		ResolvedProvider string          `json:"resolvedProvider"`
	}
	if json.Unmarshal(line, &record) != nil {
		return
	}
	var feature string
	if len(record.Feature) != 0 && (string(record.Feature) == "null" || json.Unmarshal(record.Feature, &feature) != nil) {
		return
	}
	switch feature {
	case "route":
		legs := strings.Split(record.Reason, "+")
		if legs[0] == "class-map" {
			class := record.Class
			if record.AppliedClass != nil {
				class = *record.AppliedClass
			} else if slices.Contains(legs, "phase-planning") {
				class = "hard"
			}
			if class = evalRouteClass(class); class != "" {
				s.RouteClassCounts[class]++
			}
		}
	case "route-class":
		class := evalRouteClass(record.Class)
		provider := record.ResolvedProvider
		if provider == "openCode2" {
			provider = "openCode"
		}
		if class != "" && slices.Contains([]string{"antigravity", "amp", "claude", "codex", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "goose", "grok", "kimi", "muse", "ohMyPi", "pi"}, provider) {
			if s.ProviderRouteClassCounts[provider] == nil {
				s.ProviderRouteClassCounts[provider] = make(map[string]uint64)
			}
			s.ProviderRouteClassCounts[provider][class]++
		}
	}
	if record.Usage != nil || record.Model != nil || record.Error != nil {
		s.Totals.count(record.Usage)
		totals := s.Features[feature]
		totals.count(record.Usage)
		s.Features[feature] = totals
	}
}

func evalRouteClass(class string) string {
	switch class {
	case "easy", "routine":
		return "easy"
	case "medium", "general":
		return "medium"
	case "hard", "demanding":
		return "hard"
	default:
		return ""
	}
}
