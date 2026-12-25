package backend

import "testing"

func TestParseProviderVersion(t *testing.T) {
	for _, tc := range []struct{ input, want string }{
		{"\nCodex v1.2.3-beta (build 9)\n", "1.2.3-beta"},
		{"warning without a version\nversion 1.2.3\n", ""},
		{"\n\nerror: (2.4.0)\n", "2.4.0"},
		{"[v1.2] 3.4\n", "3.4"},
		{"no version", ""},
		{"cli 1.a 2.3rc\n", "2.3rc"},
	} {
		got := parseProviderVersion(tc.input)
		if tc.want == "" && got != nil || tc.want != "" && (got == nil || *got != tc.want) {
			t.Errorf("parse %q: got %v, want %q", tc.input, got, tc.want)
		}
	}
}
