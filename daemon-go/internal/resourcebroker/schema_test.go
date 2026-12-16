package resourcebroker

import (
	"encoding/json"
	"os"
	"testing"
)

func TestSchemaCompatibility(t *testing.T) {
	var cases []struct {
		Name  string `json:"name"`
		Kind  string `json:"kind"`
		Data  string `json:"data"`
		Valid bool   `json:"valid"`
	}
	data, err := os.ReadFile("testdata/schema.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			var err error
			switch c.Kind {
			case "ledger":
				_, err = object([]byte(c.Data), ledgerSchema, false)
			case "policy":
				_, err = object([]byte(c.Data), policySchema, true)
			default:
				t.Fatal("invalid fixture kind")
			}
			if (err == nil) != c.Valid {
				t.Fatalf("valid = %v, want %v: %v", err == nil, c.Valid, err)
			}
		})
	}
}
