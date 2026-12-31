package repomap

import (
	"errors"
	"fmt"
	"math"
	"slices"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"
)

type Query struct {
	Query      string   `json:"query"`
	Intent     string   `json:"intent"`
	Path       *string  `json:"path"`
	MaxTokens  *uint64  `json:"maxTokens"`
	Anchors    []string `json:"anchors"`
	KnownPaths []string `json:"knownPaths"`
}

func scope(raw string) (string, error) {
	if utf8.RuneCountInString(raw) > 512 {
		return "", errors.New("map paths must not exceed 512 characters")
	}
	v := strings.ReplaceAll(raw, "\\", "/")
	bad := errors.New("map paths must be relative to the session workspace")
	if strings.HasPrefix(v, "/") || len(v) > 1 && v[1] == ':' {
		return "", bad
	}
	var parts []string
	for _, s := range strings.Split(v, "/") {
		switch s {
		case "..":
			return "", bad
		case "", ".":
			continue
		default:
			parts = append(parts, s)
		}
	}
	if len(parts) == 0 {
		return ".", nil
	}
	return strings.Join(parts, "/"), nil
}
func (q *Query) Validate() error {
	if strings.TrimSpace(q.Query) == "" || utf8.RuneCountInString(q.Query) > 2048 {
		return errors.New("`query` must contain 1 to 2048 characters")
	}
	switch q.Intent {
	case "":
		q.Intent = "understand"
	case "locate", "change", "understand":
	default:
		return errors.New("invalid project map intent")
	}
	invalid := errors.New("`anchors` accepts at most 16 entries of 512 characters each")
	if len(q.Anchors) > 16 {
		return invalid
	}
	for _, a := range q.Anchors {
		if utf8.RuneCountInString(a) > 512 || strings.IndexFunc(a, unicode.IsControl) >= 0 {
			return invalid
		}
	}
	if len(q.KnownPaths) > 32 {
		return errors.New("`known_paths` accepts at most 32 entries")
	}
	if q.Path != nil {
		v, err := scope(*q.Path)
		if err != nil {
			return err
		}
		q.Path = &v
	}
	for j, p := range q.KnownPaths {
		v, err := scope(p)
		if err != nil {
			return err
		}
		q.KnownPaths[j] = v
	}
	return nil
}

type Candidate struct {
	Path     string `json:"path"`
	Evidence string `json:"evidence"`
	score    int
}
type Selection struct {
	Candidates []Candidate
	other      []string
	omitted    int
}

func normalize(s string) string {
	return strings.Map(func(r rune) rune {
		if r >= 'A' && r <= 'Z' {
			return r + 'a' - 'A'
		}
		if unicode.IsLetter(r) || unicode.IsNumber(r) {
			return r
		}
		return ' '
	}, s)
}
func under(name, dir string) bool { return name == dir || strings.HasPrefix(name, dir+"/") }
func (i *Index) Select(q Query) Selection {
	var terms, anchors []string
	for _, word := range strings.Fields(normalize(q.Query)) {
		if len(word) > 1 && !has("a an and are as at be by do does for from how i in is it of on or the to what where which with", word) {
			terms = append(terms, word)
		}
	}
	for _, a := range q.Anchors {
		if a != "" {
			anchors = append(anchors, normalize(a))
		}
	}
	var ranked []Candidate
	for name, f := range i.files {
		if len(f.symbols) == 0 || q.Path != nil && !under(name, *q.Path) {
			continue
		}
		var signatures, evidence []string
		for _, s := range f.symbols {
			signatures = append(signatures, s.signature+" "+s.excerpt)
			if s.line == 0 || len(evidence) >= 5 {
				continue
			}
			line := fmt.Sprintf("line %d: %s", s.line, s.signature)
			if s.excerpt != "" {
				line += " — " + s.excerpt
			}
			evidence = append(evidence, line)
		}
		pathText, symbols := normalize(name), normalize(strings.Join(signatures, " "))
		paths, words := strings.Fields(pathText), strings.Fields(symbols)
		score := 0
		for _, term := range terms {
			if slices.Contains(paths, term) {
				score += 5
			}
			if slices.Contains(words, term) {
				score += 8
			}
		}
		for _, a := range anchors {
			if strings.Contains(pathText, a) || strings.Contains(symbols, a) {
				score += 40
			}
		}
		for _, known := range q.KnownPaths {
			if under(name, known) {
				score = max(0, score-14)
				break
			}
		}
		ranked = append(ranked, Candidate{name, limit(strings.Join(evidence, "\n"), 512), score + min(10, i.incoming[name])})
	}
	sort.Slice(ranked, func(a, b int) bool {
		if ranked[a].score != ranked[b].score {
			return ranked[a].score > ranked[b].score
		}
		return ranked[a].Path < ranked[b].Path
	})
	count := min(96, len(ranked))
	out := Selection{Candidates: ranked[:count], omitted: len(ranked) - count}
	for _, c := range ranked[count:min(count+20, len(ranked))] {
		out.other = append(out.other, c.Path)
	}
	return out
}

type Result struct {
	Query      string `json:"query"`
	Intent     string `json:"intent"`
	Text       string `json:"text"`
	Indexed    int    `json:"indexedFiles"`
	Considered int    `json:"candidatesConsidered"`
	Omitted    int    `json:"omittedCandidates"`
	Mapped     int    `json:"mappedFiles"`
	Tokens     int    `json:"estimatedTokens"`
	Truncated  bool   `json:"truncated"`
	Ranking    string `json:"ranking"`
	Fallback   string `json:"fallbackReason,omitempty"`
}

func (s Selection) order(scores []float64) (selected, other []string) {
	if len(scores) != len(s.Candidates) {
		return nil, nil
	}
	order := make([]int, len(scores))
	for j, p := range scores {
		if p < 0 || p > 1 || math.IsNaN(p) {
			return nil, nil
		}
		order[j] = j
	}
	// Stable ordering retains local score and path as tie breakers.
	sort.SliceStable(order, func(a, b int) bool { return scores[order[a]] > scores[order[b]] })
	for _, j := range order {
		name := s.Candidates[j].Path
		if scores[j] >= 0.5 {
			selected = append(selected, name)
		} else {
			other = append(other, name)
		}
	}
	return selected, other
}
func (i *Index) Render(q Query, s Selection, scores []float64, reason string) Result {
	out := Result{Query: q.Query, Intent: q.Intent, Indexed: len(i.files), Considered: len(s.Candidates), Omitted: s.omitted, Ranking: "localFallback", Truncated: s.omitted > 0}
	const empty = "No matching declarations were found in the indexed workspace.\n"
	if len(s.Candidates) == 0 {
		out.Text = empty
		out.Tokens = 16
		out.Fallback = "No indexed declarations matched the requested path scope."
		return out
	}
	selected, other := s.order(scores)
	if len(selected) == 0 || reason != "" {
		selected, other = nil, nil
		if reason == "" {
			reason = "Jev returned no usable relevance judgments."
		}
		out.Fallback = limit(reason, 180)
		for _, c := range s.Candidates {
			selected = append(selected, c.Path)
		}
	} else {
		out.Ranking = "jev"
	}
	other = append(other, s.other...)
	budget := 4096
	if q.MaxTokens != nil {
		budget = int(min(4096, max(64, *q.MaxTokens))) * 4
	}
	var text strings.Builder
	var leads []string
	for _, name := range selected {
		var block strings.Builder
		for _, item := range i.files[name].symbols {
			if item.line == 0 {
				fmt.Fprintf(&block, "  %s\n", item.signature)
				continue
			}
			fmt.Fprintf(&block, "%s:%d\n  %s\n", name, item.line, item.signature)
			if item.excerpt != "" {
				fmt.Fprintf(&block, "      %s\n", item.excerpt)
			}
		}
		if text.Len()+block.Len() <= budget*4/5 {
			text.WriteString(block.String())
			out.Mapped++
		} else if len(leads) < 20 {
			leads = append(leads, name)
		}
	}
	leads = append(leads, other[:min(20-len(leads), len(other))]...)
	if len(leads) > 0 {
		out.Truncated = true
		text.WriteString("Other candidate paths:\n")
		for _, name := range leads {
			if text.Len()+len(name)+3 > budget {
				break
			}
			fmt.Fprintf(&text, "  %s\n", name)
		}
	}
	if text.Len() == 0 {
		text.WriteString(empty)
	}
	out.Text = text.String()
	out.Tokens = (text.Len() + 3) / 4
	return out
}
