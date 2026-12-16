//go:build darwin

package storage

import "testing"

func TestSecurityQuote(t *testing.T) {
	if got := securityQuote(`a"b\c`); got != `"a\"b\\c"` {
		t.Fatalf("quoted=%q", got)
	}
}
