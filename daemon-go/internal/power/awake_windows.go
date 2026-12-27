package power

import (
	"fmt"
	"io"
	"runtime"
	"syscall"
)

func acquire(log io.Writer) func() {
	const continuous = 0x80000000
	const systemRequired = 1
	set := syscall.NewLazyDLL("kernel32.dll").NewProc("SetThreadExecutionState")
	ready, stop, done := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go func() {
		// Windows owns the assertion on the calling thread.
		runtime.LockOSThread()
		defer runtime.UnlockOSThread()
		defer close(done)
		result, _, _ := set.Call(continuous | systemRequired)
		if result == 0 {
			fmt.Fprintln(log, "could not acquire host sleep assertion")
		}
		close(ready)
		<-stop
		set.Call(continuous)
	}()
	<-ready
	return func() { close(stop); <-done }
}
