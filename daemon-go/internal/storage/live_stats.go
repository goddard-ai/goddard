package storage

import "encoding/json"

// SessionSample is the diagnostic projection shared by getDaemonStats and
// daemon-stats.jsonl. Never include transcript text or private titles.
type SessionSample struct {
	ID                 string `json:"id"`
	Title              string `json:"title,omitempty"`
	Provider           string `json:"provider"`
	Status             string `json:"status"`
	DetailLoaded       bool   `json:"detailLoaded"`
	Running            bool   `json:"running"`
	ResidentMessages   int    `json:"residentMessages"`
	ResidentActivities int    `json:"residentActivities"`
	ResidentBytes      uint64 `json:"residentBytes"`
}

// TrySessionSamples captures references to immutable published JSON. Inspect
// large transcript arrays only after releasing the live session lock.
func (s *LiveSessions) TrySessionSamples(running map[string]bool) (int, []SessionSample, bool) {
	if !s.mu.TryLock() {
		return 0, nil, false
	}
	total := len(s.sessions)
	samples := make([]SessionSample, 0)
	type detail struct{ messages, blocks json.RawMessage }
	var details []detail
	for _, id := range s.order {
		row := s.sessions[id]
		if row == nil {
			continue
		}
		loaded := sessionDetailLoaded(row)
		if !loaded && !running[id] {
			continue
		}
		sample := SessionSample{ID: id, Provider: metadataString(row, "provider"), Status: metadataString(row, "status"), DetailLoaded: loaded, Running: running[id]}
		if flag, ok := row["incognito"]; !ok || string(flag) == "false" {
			sample.Title = metadataString(row, "title")
		}
		// Raw JSON buffers dominate heap usage in the Go representation.
		for _, raw := range row {
			sample.ResidentBytes += uint64(cap(raw))
		}
		samples = append(samples, sample)
		details = append(details, detail{row["messages"], row["transcript_blocks"]})
	}
	s.mu.Unlock()
	for i, d := range details {
		// Zero-size elements skip payloads without copying message content.
		var messages []struct{}
		if json.Unmarshal(d.messages, &messages) == nil {
			samples[i].ResidentMessages = len(messages)
		}
		var blocks []struct{ Activities []struct{} }
		if json.Unmarshal(d.blocks, &blocks) == nil {
			for _, block := range blocks {
				samples[i].ResidentActivities += len(block.Activities)
			}
		}
	}
	return total, samples, true
}
