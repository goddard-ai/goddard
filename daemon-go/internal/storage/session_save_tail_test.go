package storage

import (
	"encoding/json"
	"strconv"
	"testing"
)

func TestSpliceSavedTail(t *testing.T) {
	base := sessionSaveFields(`{"messages":[{"id":"old"},{"id":"discard"}],"transcript_blocks":[{"id":"block"}]}`)
	incoming := sessionSaveFields(`{"messages":[{"id":"new"}],"transcript_blocks":[{"id":"new-block"}],"turns":[{}],"queued_messages":[{}]}`)
	verify := func(messages, blocks []sessionFields) (uint64, error) {
		if len(messages) != 1 || len(blocks) != 1 || string(messages[0]["id"]) != `"old"` {
			t.Fatalf("incorrect prefixes: %v %v", messages, blocks)
		}
		return 42, nil
	}
	tail := SessionSaveTail{SessionID: "session", MessagesFrom: 1, TranscriptBlocksFrom: 1, PrefixSignature: 42}
	for _, resident := range []bool{true, false} {
		residents, bases := map[string]sessionFields{}, map[string]sessionFields{"session": base}
		if resident {
			residents["session"] = base
		}
		got, err := spliceSavedTailVerified(incoming, tail, residents, bases, verify)
		if err != nil || string(got["messages"]) != `[{"id":"old"},{"id":"new"}]` || string(got["transcript_blocks"]) != `[{"id":"block"},{"id":"new-block"}]` {
			t.Fatalf("resident=%v: %v %v", resident, got, err)
		}
		_, retained := bases["session"]
		if retained != resident {
			t.Fatalf("resident=%v: cold base retained=%v", resident, retained)
		}
	}
	if string(incoming["messages"]) != `[{"id":"new"}]` {
		t.Fatal("mutated incoming session")
	}
}

func TestSpliceSavedTailRejectsUnverifiedHistory(t *testing.T) {
	base := sessionSaveFields(`{"messages":[{}],"transcript_blocks":[]}`)
	incoming := sessionSaveFields(`{"messages":[{}],"transcript_blocks":[{}],"turns":[{}],"queued_messages":[{}]}`)
	for _, tail := range []SessionSaveTail{
		{SessionID: "s", MessagesFrom: 1, PrefixSignature: 9},
		{SessionID: "s", MessagesFrom: 2},
		{SessionID: "s", PrefixSignature: 9},
	} {
		got, err := spliceSavedTailVerified(incoming, tail, map[string]sessionFields{"s": base}, nil, func([]sessionFields, []sessionFields) (uint64, error) { return 0, nil })
		if err != nil || string(got["detail_loaded"]) != "false" {
			t.Fatalf("tail %+v: %v %v", tail, got, err)
		}
		for _, field := range []string{"messages", "transcript_blocks", "turns", "queued_messages"} {
			if string(got[field]) != "[]" {
				t.Fatalf("tail %+v retained %s: %s", tail, field, got[field])
			}
		}
	}
}

func TestSpliceSavedTailColdEmptyPrefixNeedsNoSignature(t *testing.T) {
	incoming := sessionSaveFields(`{"messages":[{}]}`)
	bases := map[string]sessionFields{"s": {"detail_loaded": json.RawMessage("true")}}
	got, err := spliceSavedTailVerified(incoming, SessionSaveTail{SessionID: "s", PrefixSignature: 9}, nil, bases, func([]sessionFields, []sessionFields) (uint64, error) {
		t.Fatal("cold empty prefix must not be verified")
		return 0, nil
	})
	if err != nil || string(got["messages"]) != `[{}]` || len(bases) != 0 {
		t.Fatalf("got %v, bases %v, error %v", got, bases, err)
	}
}

// Exercise the real signature function with the two-message prefix used by
// waku-daemon's tail_save tests. Only the suffix crosses the save boundary.
func TestSpliceSignedMessageTail(t *testing.T) {
	base := sessionSaveFields(`{"detail_loaded":true,"messages":[
 {"id":"00000000-0000-4000-8000-000000000001","role":"user","content":"Ask","created_at":1,"streaming":false},
 {"id":"00000000-0000-4000-8000-000000000002","role":"assistant","content":"an answer","created_at":2,"streaming":false}
 ],"transcript_blocks":[]}`)
	suffix := sessionSaveFields(`{"detail_loaded":true,"messages":[{"id":"00000000-0000-4000-8000-000000000003","role":"assistant","content":"a follow-up","created_at":3,"streaming":false}],"transcript_blocks":[]}`)
	messages, err := savedObjects(base, "messages")
	if err != nil {
		t.Fatal(err)
	}
	sig, err := savedDetailPrefixSignature(messages, nil)
	if err != nil {
		t.Fatal(err)
	}
	tail := SessionSaveTail{SessionID: "s", MessagesFrom: 2, PrefixSignature: sig}
	check := func(t *testing.T, got sessionFields, err error, want ...string) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		if string(got["detail_loaded"]) != strconv.FormatBool(len(want) > 0) || string(got["transcript_blocks"]) != "[]" || got["messages"] == nil {
			t.Fatalf("unexpected detail: %s", got)
		}
		rows, err := savedObjects(got, "messages")
		if err != nil || len(rows) != len(want) {
			t.Fatalf("messages: %s, error %v", got["messages"], err)
		}
		for i, content := range want {
			if metadataString(rows[i], "content") != content {
				t.Errorf("message %d: %s, want %q", i, rows[i]["content"], content)
			}
		}
	}
	t.Run("resident", func(t *testing.T) {
		got, err := spliceSavedTail(suffix, tail, map[string]sessionFields{"s": base}, nil)
		check(t, got, err, "Ask", "an answer", "a follow-up")
	})
	t.Run("stored", func(t *testing.T) {
		got, err := spliceSavedTail(suffix, tail, nil, map[string]sessionFields{"s": base})
		check(t, got, err, "Ask", "an answer", "a follow-up")
	})
	t.Run("diverged", func(t *testing.T) {
		changed := cloneSession(base)
		diverged, err := savedObjects(changed, "messages")
		if err != nil {
			t.Fatal(err)
		}
		diverged[1]["content"] = json.RawMessage(`"someone else's answer"`)
		changed["messages"], err = json.Marshal(diverged)
		if err != nil {
			t.Fatal(err)
		}
		got, err := spliceSavedTail(suffix, tail, map[string]sessionFields{"s": changed}, nil)
		check(t, got, err)
	})
	t.Run("missing", func(t *testing.T) {
		got, err := spliceSavedTail(suffix, tail, nil, nil)
		check(t, got, err)
	})
	t.Run("complete", func(t *testing.T) {
		got, err := spliceSavedTail(base, SessionSaveTail{SessionID: "s"}, nil, nil)
		check(t, got, err, "Ask", "an answer")
	})
}
