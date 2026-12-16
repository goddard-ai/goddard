package storage

import (
	"encoding/json"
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
