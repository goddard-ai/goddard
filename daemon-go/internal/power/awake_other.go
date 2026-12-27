//go:build !darwin && !windows

package power

import "io"

// The Rust daemon has no platform assertion on these systems.
func acquire(io.Writer) func() { return func() {} }
