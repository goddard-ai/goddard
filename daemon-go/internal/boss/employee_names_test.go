package boss

import (
	"math"
	"os"
	"slices"
	"strings"
	"testing"
)

func TestEmployeeNameParity(t *testing.T) {
	raw, err := os.ReadFile("../../../crates/waku-boss/src/boss.rs")
	if err != nil {
		t.Fatal(err)
	}
	_, source, ok := strings.Cut(string(raw), "const EMPLOYEE_NAMES: &[&str] = &[")
	if !ok {
		t.Fatal("Rust employee names moved")
	}
	source, _, ok = strings.Cut(source, "];")
	if !ok {
		t.Fatal("unterminated name list")
	}
	var rust []string
	for _, field := range strings.Split(source, ",") {
		if name := strings.Trim(strings.TrimSpace(field), `"`); name != "" {
			rust = append(rust, name)
		}
	}
	if !slices.Equal(rust, strings.Fields(employeeNamePool)) {
		t.Fatal("Go and Rust employee name pools differ")
	}
}

func TestEmployeeNameSelection(t *testing.T) {
	names := []string{"Ada", "Alba", "Beth"}
	name, cursor := chooseEmployeeName(names, []string{" ada "}, 0)
	if name != "Beth" || cursor != 3 {
		t.Fatal(name, cursor)
	}
	name, cursor = chooseEmployeeName(names, []string{"ADA", "Beth"}, cursor)
	if name != "Alba" || cursor != 5 {
		t.Fatal(name, cursor)
	}
	used := slices.Clone(names)
	for c := 'A'; c <= 'Z'; c++ {
		used = append(used, "Ada "+string(c)+".")
	}
	name, cursor = chooseEmployeeName(names, used, math.MaxUint64)
	if name != "Ada AA." || cursor != math.MaxUint64 {
		t.Fatal(name, cursor)
	}
}
