package storage

import "encoding/json"

// spliceSavedTail reconstructs a client's incremental transcript using the
// resident detail in preference to a cold base. Inputs must already be decoded
// and normalized, including conversion of legacy reasoning blocks.
func spliceSavedTail(incoming sessionFields, tail SessionSaveTail, residents, bases map[string]sessionFields) (sessionFields, error) {
	return spliceSavedTailVerified(incoming, tail, residents, bases, savedDetailPrefixSignature)
}

func spliceSavedTailVerified(incoming sessionFields, tail SessionSaveTail, residents, bases map[string]sessionFields, signature func([]sessionFields, []sessionFields) (uint64, error)) (sessionFields, error) {
	result := cloneSession(incoming)
	base, resident := residents[tail.SessionID]
	resident = resident && sessionDetailLoaded(base)
	if !resident {
		base = bases[tail.SessionID]
		delete(bases, tail.SessionID)
		if tail.MessagesFrom == 0 && tail.TranscriptBlocksFrom == 0 {
			return result, nil
		}
	}
	degrade := func() (sessionFields, error) {
		result["detail_loaded"] = json.RawMessage("false")
		for _, key := range []string{"messages", "transcript_blocks", "turns", "queued_messages"} {
			result[key] = json.RawMessage("[]")
		}
		return result, nil
	}
	if base == nil {
		return degrade()
	}
	messages, err := savedObjects(base, "messages")
	if err != nil {
		return nil, err
	}
	blocks, err := savedObjects(base, "transcript_blocks")
	if err != nil {
		return nil, err
	}
	if uint64(tail.MessagesFrom) > uint64(len(messages)) || uint64(tail.TranscriptBlocksFrom) > uint64(len(blocks)) {
		return degrade()
	}
	messages, blocks = messages[:int(tail.MessagesFrom)], blocks[:int(tail.TranscriptBlocksFrom)]
	actual, err := signature(messages, blocks)
	if err != nil {
		return nil, err
	}
	if actual != tail.PrefixSignature {
		return degrade()
	}
	for _, item := range []struct {
		key    string
		prefix []sessionFields
	}{{"messages", messages}, {"transcript_blocks", blocks}} {
		suffix, err := savedObjects(result, item.key)
		if err != nil {
			return nil, err
		}
		joined := append(append([]sessionFields{}, item.prefix...), suffix...)
		result[item.key], err = json.Marshal(joined)
		if err != nil {
			return nil, err
		}
	}
	return result, nil
}
