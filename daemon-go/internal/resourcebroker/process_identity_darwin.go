//go:build darwin && cgo

package resourcebroker

/*
#include <libproc.h>
#include <sys/proc_info.h>
#include <stdint.h>
#include <limits.h>

static int broker_process_start(int pid, uint64_t *result) {
    struct proc_bsdinfo info;
    int n = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, sizeof(info));
    if (n != sizeof(info)) return 0;
    uint64_t sec = info.pbi_start_tvsec;
    uint64_t usec = info.pbi_start_tvusec;
    if (sec > UINT64_MAX / 1000000) sec = UINT64_MAX;
    else sec *= 1000000;
    *result = sec > UINT64_MAX - usec ? UINT64_MAX : sec + usec;
    return 1;
}
*/
import "C"

func processStartTime(pid uint32) (uint64, bool) {
	var stamp C.uint64_t
	ok := C.broker_process_start(C.int(int32(pid)), &stamp)
	return uint64(stamp), ok != 0
}
