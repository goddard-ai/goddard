//go:build !darwin || !arm64 || !cgo || !whistle_native

package whistle

const nativeAvailable = false

func (m *Model) Transcribe([]int16, string, string) (Result, error) { return Result{}, unavailable }
