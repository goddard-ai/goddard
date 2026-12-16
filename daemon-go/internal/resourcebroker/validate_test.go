package resourcebroker

import (
	"encoding/json"
	"os"
	"reflect"
	"testing"
)

func TestResourceValidationCompatibility(t *testing.T) {
	var cases []struct {
		Name       string         `json:"name"`
		Input      resourceSet    `json:"input"`
		Policy     resourcePolicy `json:"policy"`
		AllowEmpty bool           `json:"allow_empty"`
		Valid      bool           `json:"valid"`
		Expected   resourceSet    `json:"expected"`
	}
	data, err := os.ReadFile("testdata/resource_validation.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			before := append([]string(nil), c.Input.Exclusive...)
			got, err := validateResources(c.Input, c.Policy, c.AllowEmpty)
			if (err == nil) != c.Valid {
				t.Fatalf("valid=%v, want %v: %v", err == nil, c.Valid, err)
			}
			if !reflect.DeepEqual(before, append([]string(nil), c.Input.Exclusive...)) {
				t.Fatal("input was mutated")
			}
			if c.Valid {
				if len(got.Exclusive) == 0 {
					got.Exclusive = nil
				}
				if len(c.Expected.Exclusive) == 0 {
					c.Expected.Exclusive = nil
				}
				if !reflect.DeepEqual(got, c.Expected) {
					t.Fatalf("got %+v, want %+v", got, c.Expected)
				}
			}
		})
	}
}
