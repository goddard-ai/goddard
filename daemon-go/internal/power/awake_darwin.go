//go:build darwin && cgo

package power

/*
#cgo LDFLAGS: -framework CoreFoundation -framework IOKit
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/pwr_mgt/IOPMLib.h>

static IOReturn preventSleep(int idle, IOPMAssertionID *id) {
 return IOPMAssertionCreateWithName(
   idle ? kIOPMAssertionTypePreventUserIdleSystemSleep : kIOPMAssertionTypePreventSystemSleep,
   kIOPMAssertionLevelOn,
   CFSTR("Goddard keeps this host awake so connected devices stay reachable"),id);
}
*/
import "C"

import (
	"fmt"
	"io"
)

func acquire(log io.Writer) func() {
	var ids []C.IOPMAssertionID
	for _, idle := range []C.int{1, 0} {
		var id C.IOPMAssertionID
		if status := C.preventSleep(idle, &id); status == 0 {
			ids = append(ids, id)
		} else {
			fmt.Fprintf(log, "could not acquire host sleep assertion (%d)\n", status)
		}
	}
	return func() {
		for _, id := range ids {
			C.IOPMAssertionRelease(id)
		}
	}
}
