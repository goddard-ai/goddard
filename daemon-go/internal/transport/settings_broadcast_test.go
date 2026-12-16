package transport

import (
	"encoding/json"
	"testing"
)

func TestSettingsBroadcastSkipsSourceAndSessionFilteredFeeds(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	source, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(source)
	peer, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(peer)
	filtered, err := hub.Subscribe(Admission{}, "session")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(filtered)
	raw := json.RawMessage(`{"agent_settings_enabled":true}`)
	if err = hub.BroadcastSettingsChanged(raw, source); err != nil {
		t.Fatal(err)
	}
	raw[0] = '[' // queued messages must not alias the caller's buffer
	select {
	case msg := <-peer.Messages:
		encoded, err := json.Marshal(msg)
		if err != nil || string(encoded) != `{"type":"settingsChanged","settings":{"agent_settings_enabled":true}}` {
			t.Fatalf("settings control: %s %v", encoded, err)
		}
	default:
		t.Fatal("peer missed settings update")
	}
	select {
	case <-source.Messages:
		t.Fatal("source received its own update")
	default:
	}
	select {
	case <-filtered.Messages:
		t.Fatal("session-filtered feed received settings")
	default:
	}
	if err = hub.BroadcastSettingsChanged(json.RawMessage(`null`), nil); err == nil {
		t.Fatal("invalid settings accepted")
	}
}
