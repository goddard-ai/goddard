package power

import (
	"io"
	"testing"
)

func TestAwakeLifetime(t *testing.T) {
	a := New(io.Discard)
	acquired, released := 0, 0
	a.acquire = func(io.Writer) func() { acquired++; return func() { released++ } }
	set := func(enabled string) {
		t.Helper()
		if err := a.Apply([]byte(`{"keep_awake":` + enabled + `}`)); err != nil {
			t.Fatal(err)
		}
	}
	set("false")
	set("true")
	set("true")
	if err := a.Apply([]byte(`{"keep_awake":"false"}`)); err == nil {
		t.Fatal("invalid flag accepted")
	}
	if acquired != 1 || released != 0 {
		t.Fatal(acquired, released)
	}
	set("false")
	set("false")
	if released != 1 {
		t.Fatal("assertion survived disable")
	}
	set("true")
	a.Close()
	a.Close()
	set("true")
	if acquired != 2 || released != 2 {
		t.Fatal(acquired, released)
	}
}
