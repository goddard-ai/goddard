//go:build darwin || linux

package resourcebroker

import "testing"

func TestDecodeOperationWireContract(t *testing.T) {
	id := "12345678-1234-4234-8234-123456789abc"
	cases := []struct {
		name, raw string
		valid     bool
		check     func(Operation) bool
	}{
		{"default wait and omitted parent", `{"action":"acquire","resources":{"native_builds":1},"purpose":"build","holder_pid":42}`, true, func(o Operation) bool { return o.WaitSeconds == 600 && o.Parent == "" && o.Resources.NativeBuilds == 1 }},
		{"zero wait and nullable parent", `{"action":"acquire","resources":{},"purpose":"build","holder_pid":0,"wait_seconds":0,"parent":null}`, true, func(o Operation) bool { return o.WaitSeconds == 0 && o.Parent == "" }},
		{"status null", `{"action":"status","id":null}`, true, func(o Operation) bool { return o.ID == "" }},
		{"attach", `{"action":"attach","id":"` + id + `","workload_pid":3}`, true, func(o Operation) bool { return o.ID == id && o.WorkloadPID == 3 }},
		{"admission", `{"action":"admission","id":"` + id + `","resources":{},"purpose":"queue","claim":{"daemon":"` + id + `","provider":"p","model":"m","live_limit":1,"hard_cap":2}}`, true, func(o Operation) bool { return o.Claim.Daemon == id }},
		{"admission ignores unknown case variants", `{"action":"admission","id":"` + id + `","resources":{},"purpose":"queue","claim":{"daemon":"` + id + `","Daemon":"ffffffff-ffff-4fff-8fff-ffffffffffff","provider":"p","model":"m","live_limit":1,"hard_cap":2,"Live_Limit":99,"ALLOW_BURST":true}}`, true, func(o Operation) bool { return o.Claim.Daemon == id && o.Claim.LiveLimit == 1 && !o.Claim.AllowBurst }},
		{"missing required", `{"action":"acquire","resources":{},"purpose":"build"}`, false, nil},
		{"unknown operation field", `{"action":"status","holder_pid":1}`, false, nil},
		{"unknown resource field", `{"action":"acquire","resources":{"gpu":1},"purpose":"build","holder_pid":1}`, false, nil},
		{"acquire identity is daemon-owned", `{"action":"acquire","id":"` + id + `","resources":{},"purpose":"build","holder_pid":1}`, false, nil},
		{"acquire rejects forged task", `{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":42,"task":"forged"}`, false, nil},
		{"duplicate field", `{"action":"status","action":"status"}`, false, nil},
		{"null required number", `{"action":"finish","id":"` + id + `","holder_pid":null}`, false, nil},
		{"negative number", `{"action":"finish","id":"` + id + `","holder_pid":-1}`, false, nil},
		{"invalid uuid", `{"action":"cancel","id":"bad"}`, false, nil},
		{"unknown action", `{"action":"invented"}`, false, nil},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			operation, err := DecodeOperation([]byte(tc.raw))
			if (err == nil) != tc.valid {
				t.Fatalf("DecodeOperation error = %v", err)
			}
			if err == nil && tc.check != nil && !tc.check(operation) {
				t.Fatalf("unexpected operation: %+v", operation)
			}
		})
	}
}
