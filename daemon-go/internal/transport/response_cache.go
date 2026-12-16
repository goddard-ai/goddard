package transport

import (
	"bytes"
	"encoding/json"
	"errors"
	"sync"
)

const maxCachedResponses = 2048
const maxCachedResponseBytes = 24 * 1024 * 1024
const nilRequestID = "00000000-0000-0000-0000-000000000000"

type cachedResponse struct {
	id      string
	outcome json.RawMessage
}

// ResponseCache retains completed response outcomes for request retries. It
// is bounded by count and serialized bytes. Lookup and insert are individually
// synchronized; concurrent requests with the same ID can still both execute,
// just as with the Rust cache. It is not an in-flight deduplication mechanism.
type ResponseCache struct {
	mu                 sync.Mutex
	entries            [maxCachedResponses]cachedResponse
	head, count, bytes int
}

// Store accepts a serialized ResponseOutcome. Notification IDs are ignored;
// blobData results are deliberately not retained. The JSON is compacted for
// accounting, and the cache owns its copy independently of the caller.
func (c *ResponseCache) Store(requestID string, outcome json.RawMessage) error {
	if requestID == nilRequestID {
		return nil
	}
	var compact bytes.Buffer
	if err := json.Compact(&compact, outcome); err != nil {
		return err
	}
	raw := compact.Bytes()
	var envelope struct {
		Status  string `json:"status"`
		Payload struct {
			Type string `json:"type"`
		} `json:"payload"`
	}
	if err := json.Unmarshal(raw, &envelope); err != nil {
		return err
	}
	if envelope.Status != "ok" && envelope.Status != "error" {
		return errors.New("invalid response outcome status")
	}
	if envelope.Status == "ok" && envelope.Payload.Type == "blobData" {
		return nil
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	// Rust appends before evicting, so a single oversized outcome evicts every
	// older entry as well as itself.
	for c.count > 0 && (c.count >= maxCachedResponses || c.bytes+len(raw) > maxCachedResponseBytes) {
		c.evict()
	}
	if len(raw) > maxCachedResponseBytes {
		return nil
	}
	index := (c.head + c.count) % len(c.entries)
	c.entries[index] = cachedResponse{id: requestID, outcome: append(json.RawMessage(nil), raw...)}
	c.count++
	c.bytes += len(raw)
	return nil
}
func (c *ResponseCache) evict() {
	item := c.entries[c.head]
	c.bytes -= len(item.outcome)
	c.entries[c.head] = cachedResponse{}
	c.head = (c.head + 1) % len(c.entries)
	c.count--
}

// Lookup returns the newest matching outcome without refreshing its FIFO age.
// The returned bytes are a copy and may be modified by the caller.
func (c *ResponseCache) Lookup(requestID string) (json.RawMessage, bool) {
	if requestID == nilRequestID {
		return nil, false
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	for i := c.count - 1; i >= 0; i-- {
		item := c.entries[(c.head+i)%len(c.entries)]
		if item.id == requestID {
			return append(json.RawMessage(nil), item.outcome...), true
		}
	}
	return nil, false
}
