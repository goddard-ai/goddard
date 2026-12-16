package resourcebroker

import (
	"encoding/json"
	"os"
	"reflect"
	"testing"
)

type fixtureProcesses struct{}

func (fixtureProcesses) alive(pid uint32) bool                   { return pid == 11 }
func (fixtureProcesses) groupAlive(pid uint32) bool              { return pid == 13 }
func (fixtureProcesses) startTime(pid uint32) (uint64, bool)     { return 1234, pid == 13 }
func (fixtureProcesses) reap(_ *reservation, _ uint32, _ uint64) {}

func TestRetentionCompatibility(t *testing.T) {
	var cases []struct {
		Name        string      `json:"name"`
		Row         reservation `json:"row"`
		Observation observation `json:"observation"`
		Kept        bool        `json:"kept"`
		Cancelled   bool        `json:"cancelled"`
		Resources   resourceSet `json:"resources"`
	}
	data, err := os.ReadFile("testdata/retention.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			rows := reconcileReservations([]reservation{c.Row}, c.Observation, 100, fixtureProcesses{})
			if (len(rows) == 1) != c.Kept {
				t.Fatalf("kept = %v, want %v", len(rows) == 1, c.Kept)
			}
			if c.Kept && (rows[0].Cancelled != c.Cancelled || !reflect.DeepEqual(rows[0].Resources, c.Resources)) {
				t.Fatalf("retained row = %+v; want cancelled=%v resources=%+v", rows[0], c.Cancelled, c.Resources)
			}
		})
	}
}
