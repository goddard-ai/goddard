//go:build darwin || linux

package storage

import "testing"

func TestProductionDataDirectory(t *testing.T) {
	for _, tc := range []struct {
		platform string
		env      map[string]string
		want     string
	}{
		{"darwin", map[string]string{"HOME": "/home/user", "GODDARD_DATA_DIR": "/debug"}, "/home/user/Library/Application Support/Goddard"},
		{"linux", map[string]string{"HOME": "/home/user", "XDG_DATA_HOME": "relative"}, "/home/user/.local/share/Goddard"},
		{"linux", map[string]string{"XDG_DATA_HOME": "/xdg"}, "/xdg/Goddard"},
		{"linux", nil, "/tmp/Goddard"},
		{"darwin", map[string]string{"GODDARD_DEV_DATA_DIR": "/override"}, "/override"},
	} {
		if got := productionDataDirectory(tc.platform, func(key string) string { return tc.env[key] }, "/tmp"); got != tc.want {
			t.Errorf("%s with %v: got %q, want %q", tc.platform, tc.env, got, tc.want)
		}
	}
}
