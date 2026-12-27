package usage

import (
	"context"
	"encoding/json"
	"io"
	"maps"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

const ratesURL = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json"

// The Rust disk cache stores input, output, cache read and cache creation in order.
type rate [4]float64
type rates map[string]rate
type rateCache struct {
	Fetched int64 `json:"fetched_at_ms"`
	Rates   rates `json:"rates"`
}

func normalize(name string) string {
	name = strings.ToLower(strings.TrimSpace(name))
	return name[strings.LastIndexByte(name, '/')+1:]
}

func (r rates) lookup(model string) (rate, bool) {
	name := normalize(model)
	switch name {
	case "", "<synthetic>", "synthetic", "opus", "sonnet", "haiku", "fable":
		return rate{}, false
	}
	v, ok := r[name]
	return v, ok
}

func readCache(path string) rateCache {
	data, err := os.ReadFile(path)
	if err != nil {
		return rateCache{}
	}
	var doc struct {
		Fetched *int64                `json:"fetched_at_ms"`
		Rates   map[string][]*float64 `json:"rates"`
	}
	if json.Unmarshal(data, &doc) != nil || doc.Fetched == nil {
		return rateCache{}
	}
	out := rateCache{*doc.Fetched, rates{}}
	for name, values := range doc.Rates {
		var row rate
		for i := range row {
			if len(values) <= i || values[i] == nil {
				return rateCache{}
			}
			row[i] = *values[i]
		}
		out.Rates[name] = row
	}
	return out
}

func fetchRates(ctx context.Context, client *http.Client) rates {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, ratesURL, nil)
	if err != nil {
		return nil
	}
	req.Header.Set("Accept", "application/json")
	resp, err := client.Do(req)
	if err != nil {
		return nil
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil
	}
	var doc object
	if json.NewDecoder(io.LimitReader(resp.Body, 32<<20)).Decode(&doc) != nil {
		return nil
	}
	out := rates{}
	for _, name := range slices.Sorted(maps.Keys(doc)) {
		entry := nested(doc, name)
		input, ok := entry["input_cost_per_token"].(float64)
		if !ok {
			continue
		}
		output, ok := entry["output_cost_per_token"].(float64)
		if !ok {
			continue
		}
		read, ok := entry["cache_read_input_token_cost"].(float64)
		if !ok {
			read = input
		}
		create, ok := entry["cache_creation_input_token_cost"].(float64)
		if !ok {
			create = input
		}
		out[normalize(name)] = rate{input, output, read, create}
	}
	return out
}

func (c rateCache) save(path string) {
	data, err := json.Marshal(c)
	if err != nil {
		return
	}
	f, err := os.CreateTemp(filepath.Dir(path), ".usage-rates-*")
	if err != nil {
		return
	}
	defer os.Remove(f.Name())
	_, err = f.Write(data)
	if f.Close() == nil && err == nil {
		_ = os.Rename(f.Name(), path)
	}
}

func loadRates(ctx context.Context, path string, client *http.Client) (rates, string) {
	cached := readCache(path)
	now := time.Now()
	if len(cached.Rates) > 0 && now.Sub(time.UnixMilli(cached.Fetched)) < 24*time.Hour {
		return cached.Rates, "cached"
	}
	if fresh := fetchRates(ctx, client); len(fresh) > 0 {
		rateCache{now.UnixMilli(), fresh}.save(path)
		return fresh, "fresh"
	}
	if len(cached.Rates) > 0 {
		return cached.Rates, "cached"
	}
	return nil, "unavailable"
}
