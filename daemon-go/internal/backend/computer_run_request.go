package backend

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"maps"
	"net/url"
	"regexp"
	"slices"
	"strings"
	"unicode/utf8"
)

type browserRequest struct {
	URL, Goal  string
	Values     map[string]string
	Verify     *browserVerification
	MaxActions *uint8
	TimeoutMS  *uint64
}
type browserVerification struct {
	URLContains  *string
	TextContains []string
	Fields       map[string]string
}

type browserSnapshot struct {
	Status, Outline string
	Page            struct{ URL, Title string }
	Refs            []browserRef
}
type browserRef struct {
	ID                     string `json:"ref"`
	Name, Role, Visibility string
	Value                  *string
	Actions                []string
	States                 map[string]any
}

func browserLabel(s string) string { return strings.ToLower(strings.Join(strings.Fields(s), " ")) }

func (r browserRequest) validate() string {
	if strings.TrimSpace(r.Goal) == "" || utf8.RuneCountInString(r.Goal) > 4000 {
		return "goal_must_be_1_to_4000_characters"
	}
	if len(r.URL) > 4096 {
		return "url_too_long"
	}
	u, err := url.Parse(r.URL)
	if err != nil || u.Scheme == "" {
		return "invalid_url"
	}
	if (u.Scheme != "http" && u.Scheme != "https") || u.Hostname() == "" || u.User != nil {
		return "url_must_be_http_or_https_without_embedded_credentials"
	}
	seen := map[string]bool{}
	size := 0
	for key, value := range r.Values {
		label := browserLabel(key)
		size += len(key) + len(value)
		if label == "" || seen[label] || utf8.RuneCountInString(key) > 256 || utf8.RuneCountInString(value) > 8192 {
			return "invalid_supplied_values"
		}
		seen[label] = true
	}
	if len(seen) > 32 || size > 32<<10 {
		return "invalid_supplied_values"
	}
	if r.MaxActions != nil && (*r.MaxActions < 1 || *r.MaxActions > 32) {
		return "max_actions_must_be_1_to_32"
	}
	if r.TimeoutMS != nil && (*r.TimeoutMS < 1 || *r.TimeoutMS > 120000) {
		return "timeout_ms_must_be_1_to_120000"
	}
	if v := r.Verify; v != nil {
		const invalid = "invalid_verification_conditions"
		if v.URLContains == nil && len(v.TextContains)+len(v.Fields) == 0 || len(v.TextContains) > 16 || len(v.Fields) > 32 {
			return invalid
		}
		if v.URLContains != nil && (*v.URLContains == "" || len(*v.URLContains) > 512) {
			return invalid
		}
		for _, piece := range v.TextContains {
			if piece == "" || len(piece) > 512 {
				return invalid
			}
		}
		for key, value := range v.Fields {
			if strings.TrimSpace(key) == "" || len(key) > 256 || len(value) > 8192 {
				return invalid
			}
		}
	}
	return ""
}

func (v browserVerification) checks(s *browserSnapshot) ([]evalFields, bool) {
	var checks []evalFields
	all := true
	add := func(kind string, passed bool, field string) {
		check := evalFields{"kind": kind, "passed": passed}
		if field != "" {
			check["field"] = field
		}
		checks = append(checks, check)
		all = all && passed
	}
	if v.URLContains != nil {
		add("urlContains", strings.Contains(s.Page.URL, *v.URLContains), "")
	}
	for _, piece := range v.TextContains {
		add("textContains", strings.Contains(strings.ToLower(s.Outline), strings.ToLower(piece)), "")
	}
	for _, key := range slices.Sorted(maps.Keys(v.Fields)) {
		pass := slices.ContainsFunc(s.Refs, func(item browserRef) bool {
			return item.Value != nil && *item.Value == v.Fields[key] && browserLabel(item.Name) == browserLabel(key)
		})
		add("fieldEquals", pass, key)
	}
	return checks, all
}

// Longest first prevents overlapping values from leaving a suffix visible.
// Literal matching also keeps supplied punctuation out of the regexp syntax.
func (r browserRequest) redactor() func(string) string {
	values := slices.Collect(maps.Values(r.Values))
	if v := r.Verify; v != nil {
		values = append(values, v.TextContains...)
		values = slices.AppendSeq(values, maps.Values(v.Fields))
		if v.URLContains != nil {
			values = append(values, *v.URLContains)
		}
	}
	slices.SortFunc(values, func(a, b string) int { return len(b) - len(a) })
	var patterns []string
	for _, value := range values {
		if value != "" {
			patterns = append(patterns, regexp.QuoteMeta(value))
		}
	}
	if len(patterns) == 0 {
		return func(s string) string { return s }
	}
	// Replace in one pass. Values like "a" and "e" must never expand the
	// replacement marker recursively or obscure a longer matching value.
	pattern, err := regexp.Compile("(?i)" + strings.Join(patterns, "|"))
	if err != nil {
		return func(string) string { return "[supplied value]" }
	}
	return func(text string) string { return pattern.ReplaceAllLiteralString(text, "[supplied value]") }

}

func browserLimit(s string, n int) string {
	for i := range s {
		if n == 0 {
			return s[:i] + "…"
		}
		n--
	}
	return s
}

func browserURL(raw string) string {
	u, err := url.Parse(raw)
	if err != nil || !u.IsAbs() {
		return "unavailable"
	}
	u.User = nil
	u.RawQuery = ""
	u.ForceQuery = false
	u.Fragment = ""
	if u.Host != "" && u.Path == "" {
		u.Path = "/"
	}
	return browserLimit(u.String(), 1024)
}

func (s browserSnapshot) fingerprint() string {
	// Browser reference identifiers change on every observation.
	s.Refs = slices.Clone(s.Refs)
	for i := range s.Refs {
		s.Refs[i].ID = ""
	}
	data, _ := json.Marshal(s)
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}
