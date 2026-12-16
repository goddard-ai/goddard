package storage

import (
	"encoding/json"
	"errors"
)

// splitSessionToolText removes activity text from the detail blob only when
// every payload has an unambiguous transcript-index anchor. Payload content is
// already prepared from the original session by PrepareSessionTranscriptIndex.
func splitSessionToolText(detail string, messageCount int) (string, int, error) {
	var fields sessionFields
	if json.Unmarshal([]byte(detail), &fields) != nil {
		return "", 0, errors.New("invalid session detail")
	}
	if metadataBool(fields, "details_pruned") {
		return detail, 0, nil
	}
	blocks, err := savedObjects(fields, "transcript_blocks")
	if err != nil {
		return "", 0, err
	}
	type blockActivities struct {
		content    sessionFields
		activities []sessionFields
	}
	parsed := make([]blockActivities, len(blocks))
	ids := make(map[string]bool)
	count, total := 0, uint64(0)
	ambiguous := false
	for i, block := range blocks {
		anchor, err := saveUint(block, "after_message")
		if err != nil {
			return "", 0, err
		}
		if anchor > uint64(messageCount) {
			ambiguous = true
		}
		if err := json.Unmarshal(block["content"], &parsed[i].content); err != nil || parsed[i].content == nil {
			return "", 0, errors.New("invalid block content")
		}
		if metadataString(parsed[i].content, "kind") != "activities" {
			return detail, 0, nil
		}
		parsed[i].activities, err = savedObjects(parsed[i].content, "data")
		if err != nil {
			return "", 0, err
		}
		for _, activity := range parsed[i].activities {
			id, err := savedID(activity, "id")
			if err != nil || id == "" {
				return "", 0, errors.New("invalid activity ID")
			}
			if ids[id] {
				ambiguous = true
			}
			ids[id] = true
			for _, key := range []string{"detail", "arguments", "output"} {
				if !saveNonNull(activity[key]) {
					continue
				}
				var value string
				if json.Unmarshal(activity[key], &value) != nil {
					return "", 0, errors.New("invalid activity text")
				}
				count++
				total += uint64(len(value))
			}
		}
	}
	if total < 64*1024 || ambiguous {
		return detail, 0, nil
	}
	for i := range blocks {
		for _, activity := range parsed[i].activities {
			delete(activity, "detail")
			delete(activity, "arguments")
			delete(activity, "output")
		}
		parsed[i].content["data"], err = json.Marshal(parsed[i].activities)
		if err != nil {
			return "", 0, err
		}
		blocks[i]["content"], err = json.Marshal(parsed[i].content)
		if err != nil {
			return "", 0, err
		}
	}
	fields["transcript_blocks"], err = json.Marshal(blocks)
	if err != nil {
		return "", 0, err
	}
	encoded, err := json.Marshal(fields)
	return string(encoded), count, err
}
