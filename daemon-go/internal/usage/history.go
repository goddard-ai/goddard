package usage

import (
	"cmp"
	"maps"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

type amount struct {
	Cost   float64 `json:"costUsd"`
	Tokens uint64  `json:"totalTokens"`
}

func (a *amount) add(cost float64, tokens uint64) { a.Cost += cost; a.Tokens += tokens }

type split struct {
	amount
	Providers [2]amount `json:"byProvider"`
}

type group struct {
	split
	sessions map[[2]string]bool
	models   map[string]float64
	last     string
	active   int
}

type history struct {
	since, until string
	roots        []string
	prices       rates
	seen         map[string]bool
	sessions     map[[2]string]bool
	tokens       totals
	amount
	savings                   float64
	records, reported, priced int
	providers                 map[string]*amount
	models                    map[[2]string]*amount
	days                      map[string]*split
	months, projects          map[string]*group
}

func newHistory(start, end time.Time, roots []string, prices rates) *history {
	roots = slices.Clone(roots)
	slices.SortStableFunc(roots, func(a, b string) int { return cmp.Compare(len(b), len(a)) })
	return &history{since: start.Format(time.DateOnly), until: end.Format(time.DateOnly), roots: roots, prices: prices,
		seen: map[string]bool{}, sessions: map[[2]string]bool{}, providers: map[string]*amount{}, models: map[[2]string]*amount{},
		days: map[string]*split{}, months: map[string]*group{}, projects: map[string]*group{}}
}

func (h *history) project(cwd string) string {
	if cwd == "" {
		return ""
	}
	for _, root := range h.roots {
		rel, err := filepath.Rel(root, cwd)
		if err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
			return root
		}
	}
	return cwd
}

func bucket[K comparable, V any](m map[K]*V, k K) *V {
	if m[k] == nil {
		m[k] = new(V)
	}
	return m[k]
}

func (h *history) add(r record) {
	if r.key != "" {
		if h.seen[r.key] {
			return
		}
		h.seen[r.key] = true
	}
	day := r.at.Local().Format(time.DateOnly)
	if day < h.since || day > h.until {
		return
	}
	h.records++
	t := r.tokens
	h.tokens.Input += t.Input
	h.tokens.Cached += t.Cached
	h.tokens.Creation += t.Creation
	h.tokens.Output += t.Output
	h.tokens.Reasoning += t.Reasoning
	price, ok := h.prices.lookup(r.model)
	h.savings += float64(t.Cached) * (price[0] - price[2])
	var cost float64
	if r.cost != nil {
		cost = *r.cost
		h.reported++
	} else if ok {
		cost = float64(t.Input)*price[0] + float64(t.Cached)*price[2] + float64(t.Creation)*price[3] + float64(t.Output)*price[1]
		h.priced++
	}
	n := t.total()
	h.amount.add(cost, n)
	bucket(h.providers, r.provider).add(cost, n)
	bucket(h.models, [2]string{r.provider, r.model}).add(cost, n)
	idx := 0
	if r.provider == "codex" {
		idx = 1
	}
	d := bucket(h.days, day)
	month := bucket(h.months, day[:7]+"-01")
	project := bucket(h.projects, h.project(r.cwd))
	if d.Tokens == 0 && n > 0 {
		month.active++
	}
	for _, s := range []*split{d, &month.split, &project.split} {
		s.add(cost, n)
		s.Providers[idx].add(cost, n)
	}
	id := [2]string{r.provider, r.session}
	if r.session != "" {
		h.sessions[id] = true
	}
	for _, g := range []*group{month, project} {
		if g.models == nil {
			g.models = map[string]float64{}
			g.sessions = map[[2]string]bool{}
		}
		g.models[r.model] += cost
		if r.session != "" {
			g.sessions[id] = true
		}
		g.last = max(g.last, day)
	}
}

func share(part, total float64) float64 {
	if total == 0 {
		return 0
	}
	return part / total
}

func (g *group) summary() object {
	names := slices.Sorted(maps.Keys(g.models))
	slices.SortStableFunc(names, func(a, b string) int { return cmp.Compare(g.models[b], g.models[a]) })
	top := make([][2]any, 0, len(names))
	for _, name := range names {
		top = append(top, [2]any{name, g.models[name]})
	}
	return object{"costUsd": g.Cost, "totalTokens": g.Tokens, "byProvider": g.Providers, "sessions": len(g.sessions), "topModels": top}
}

func ranked(a, b object) int {
	if c := cmp.Compare(b["costUsd"].(float64), a["costUsd"].(float64)); c != 0 {
		return c
	}
	return cmp.Compare(b["totalTokens"].(uint64), a["totalTokens"].(uint64))
}

func (h *history) result() object {
	providers, models, daily, months, projects := []object{}, []object{}, []object{}, []object{}, []object{}
	for name, v := range h.providers {
		providers = append(providers, object{"provider": name, "costUsd": v.Cost, "totalTokens": v.Tokens,
			"costShare": share(v.Cost, h.Cost), "tokenShare": share(float64(v.Tokens), float64(h.Tokens))})
	}
	for k, v := range h.models {
		models = append(models, object{"provider": k[0], "model": k[1], "costUsd": v.Cost, "totalTokens": v.Tokens,
			"costShare": share(v.Cost, h.Cost)})
	}
	for _, day := range slices.Sorted(maps.Keys(h.days)) {
		d := h.days[day]
		daily = append(daily, object{"day": day, "costUsd": d.Cost, "totalTokens": d.Tokens, "byProvider": d.Providers})
	}
	for _, first := range slices.Sorted(maps.Keys(h.months)) {
		g := h.months[first]
		m := g.summary()
		m["firstDay"] = first
		m["activeDays"] = g.active
		months = append(months, m)
	}
	for path, g := range h.projects {
		p := g.summary()
		p["path"] = path
		p["lastDay"] = g.last
		p["costShare"] = share(g.Cost, h.Cost)
		projects = append(projects, p)
	}
	slices.SortFunc(providers, ranked)
	slices.SortFunc(models, ranked)
	slices.SortFunc(projects, ranked)
	fraction := func(n int) float64 { return share(float64(n), float64(h.records)) }
	return object{
		"sinceDay": h.since, "untilDay": h.until, "totals": h.tokens,
		"totalTokens": h.Tokens, "costUsd": h.Cost, "records": h.records, "sessions": len(h.sessions),
		"providers": providers, "models": models, "daily": daily, "months": months, "projects": projects,
		"quality": object{
			"providerReportedShare": fraction(h.reported), "modelPricedShare": fraction(h.priced),
			"unpricedShare": fraction(h.records - h.reported - h.priced), "cacheSavingsUsd": h.savings,
		},
	}
}
