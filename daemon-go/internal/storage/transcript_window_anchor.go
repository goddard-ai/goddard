package storage

import (
	"encoding/json"
	"errors"
)

// fitAroundAnchor preserves a requested message and its range descriptors
// while keeping its serialized entry within the requested entry budget.
func fitAroundAnchor(entry *windowEntry, budget int) error {
	fits := func() bool {
		encoded, err := json.Marshal(entry)
		return err == nil && len(encoded)+2 <= budget // enclosing array brackets
	}
	if fits() {
		return nil
	}
	if entry.Data.Kind != "message" || entry.Data.Message == nil {
		return errors.New("transcript anchor metadata exceeds the byte budget")
	}
	content, ok := entry.Data.Message["content"].(string)
	if !ok {
		return errors.New("invalid transcript anchor content")
	}
	display, hasDisplay := entry.Data.Message["display_content"].(string)
	var contentBytes uint64
	var hasContent bool
	for _, descriptor := range entry.Data.Payloads {
		if descriptor.Field == "content" && descriptor.Available {
			contentBytes, hasContent = descriptor.Bytes, true
			break
		}
	}
	if !hasContent || contentBytes < uint64(len(content)) {
		return errors.New("invalid transcript anchor descriptor")
	}
	if hasDisplay {
		found := false
		for _, descriptor := range entry.Data.Payloads {
			if descriptor.Field == "displayContent" && descriptor.Available && descriptor.Bytes >= uint64(len(display)) {
				found = true
				break
			}
		}
		if !found {
			return errors.New("invalid transcript anchor descriptor")
		}
	}
	setContent := func(value string) {
		entry.Data.Message["content"] = value
		if uint64(len(value)) < contentBytes {
			entry.Data.ContentWindow = map[string]uint64{"offset": 0, "len": uint64(len(value)), "total": contentBytes}
		} else {
			entry.Data.ContentWindow = nil
		}
	}
	setContent("")
	if hasDisplay {
		entry.Data.Message["display_content"] = ""
	}
	if !fits() {
		return errors.New("transcript anchor metadata exceeds the byte budget")
	}
	// The displayed text takes priority when it is distinct from provider
	// input; both fields retain descriptors for subsequent range reads.
	if hasDisplay {
		fitUTF8Prefix(display, func(value string) { entry.Data.Message["display_content"] = value }, fits)
	}
	fitUTF8Prefix(content, setContent, fits)
	return nil
}

func fitUTF8Prefix(value string, set func(string), fits func() bool) {
	set(value)
	if fits() {
		return
	}
	set("")
	lo, hi := 0, len(value)
	for lo < hi {
		mid := lo + (hi-lo+1)/2
		end := mid
		for end > 0 && end < len(value) && value[end]&0xc0 == 0x80 {
			end--
		}
		set(value[:end])
		if fits() {
			lo = mid
		} else {
			hi = mid - 1
		}
	}
	end := lo
	for end > 0 && end < len(value) && value[end]&0xc0 == 0x80 {
		end--
	}
	set(value[:end])
}
