package backend

import (
	"encoding/json"
	"testing"
)

func TestTaskViewWireValidation(t *testing.T) {
	cases := []struct {
		raw            string
		valid, compact bool
	}{
		{`{"type":"setTaskView","detail":true,"generation":3}`, true, false},
		{`{"type":"setTaskView","detail":false,"generation":0,"payloads":{"kind":"compact"}}`, true, true},
		{`{"type":"setTaskView","detail":false,"generation":1,"payloads":{"kind":"all"}}`, true, false},
		{`{"type":"setTaskView","generation":1}`, false, false},
		{`{"type":"setTaskView","detail":null,"generation":1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":-1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"generation":2}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":null}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"other"}}`, false, false},
	}
	for _, c := range cases {
		got, err := parseTaskView(json.RawMessage(c.raw))
		if (err == nil) != c.valid || (err == nil && got.Compact != c.compact) {
			t.Fatalf("%s: %+v %v", c.raw, got, err)
		}
	}
}
