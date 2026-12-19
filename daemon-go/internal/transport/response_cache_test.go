package transport

import (
	"encoding/json"
	"fmt"
	"strings"
	"sync"
	"testing"
)

func TestResponseCacheRetriesAndExclusions(t *testing.T) {
	var cache ResponseCache
	first := json.RawMessage(` { "status":"ok", "payload":{"type":"ack"} } `)
	if err := cache.Store("id", first); err != nil {
		t.Fatal(err)
	}
	first[5] = 'x'
	got, ok := cache.Lookup("id")
	if !ok || string(got) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("%s %v", got, ok)
	}
	got[0] = 'x'
	got, _ = cache.Lookup("id")
	if got[0] != '{' {
		t.Fatal("lookup returned shared storage")
	}
	if err := cache.Store("id", json.RawMessage(`{"status":"error","error":{"message":"new"}}`)); err != nil {
		t.Fatal(err)
	}
	got, _ = cache.Lookup("id")
	if !strings.Contains(string(got), "new") {
		t.Fatalf("not newest: %s", got)
	}
	if err := cache.Store("blob", json.RawMessage(`{"status":"ok","payload":{"type":"blobData","bytes":"abc"}}`)); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup("blob"); ok {
		t.Fatal("blob was cached")
	}
	if err := cache.Store(nilRequestID, json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup(nilRequestID); ok {
		t.Fatal("notification cached")
	}
	if err := cache.Store("bad", json.RawMessage(`{`)); err == nil {
		t.Fatal("accepted invalid JSON")
	}
}
func TestResponseCacheEviction(t *testing.T) {
	var cache ResponseCache
	outcome := json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)
	for i := 0; i < maxCachedResponses+1; i++ {
		if err := cache.Store(fmt.Sprint(i), outcome); err != nil {
			t.Fatal(err)
		}
	}
	if _, ok := cache.Lookup("0"); ok {
		t.Fatal("oldest entry survived count limit")
	}
	if _, ok := cache.Lookup("1"); !ok {
		t.Fatal("next entry evicted")
	}
	const rustByteBudget = 24 * 1024 * 1024
	if maxCachedResponseBytes != rustByteBudget {
		t.Fatalf("response cache budget %d, want %d", maxCachedResponseBytes, rustByteBudget)
	}
	huge := json.RawMessage(`{"status":"ok","payload":{"type":"cursor","cursor":"` + strings.Repeat("x", rustByteBudget+1) + `"}}`)
	if err := cache.Store("huge", huge); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup("huge"); ok {
		t.Fatal("oversized entry retained")
	}
	if _, ok := cache.Lookup("1"); ok {
		t.Fatal("older entry survived oversized insert")
	}
	if err := cache.Store("ack", outcome); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup("ack"); !ok {
		t.Fatal("ack not retained after oversized response")
	}
	if _, ok := cache.Lookup("huge"); ok {
		t.Fatal("oversized entry returned after storing ack")
	}
	large := json.RawMessage(`{"status":"error","error":{"message":"` + strings.Repeat("y", maxCachedResponseBytes/2) + `"}}`)
	if err := cache.Store("large1", large); err != nil {
		t.Fatal(err)
	}
	if err := cache.Store("large2", large); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup("large1"); ok {
		t.Fatal("byte budget did not evict oldest entry")
	}
	if _, ok := cache.Lookup("large2"); !ok {
		t.Fatal("byte budget evicted newest entry")
	}
	if err := cache.Store("after", outcome); err != nil {
		t.Fatal(err)
	}
	if _, ok := cache.Lookup("after"); !ok {
		t.Fatal("cache unusable after eviction")
	}
}
func TestResponseCacheConcurrentAccess(t *testing.T) {
	var cache ResponseCache
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			for n := 0; n < 100; n++ {
				id := fmt.Sprintf("%d:%d", i, n)
				if err := cache.Store(id, json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)); err != nil {
					t.Error(err)
				}
				cache.Lookup(id)
			}
		}(i)
	}
	wg.Wait()
}
