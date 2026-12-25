package runtimeipc

import (
	"fmt"
	"sync"
	"sync/atomic"
	"testing"
)

func TestDeferredIngressIsUniqueAndBoundedPerController(t *testing.T) {
	controller := &SharedController{}
	var winners atomic.Int32
	var wg sync.WaitGroup
	for i := 0; i < 32; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if controller.TryTrackDeferredIngress("same") {
				winners.Add(1)
			}
		}()
	}
	wg.Wait()
	if winners.Load() != 1 || !controller.DeferredIngressActive("same") {
		t.Fatal("duplicate request was tracked more than once")
	}
	for i := 0; i < 63; i++ {
		if !controller.TryTrackDeferredIngress(fmt.Sprintf("id-%d", i)) {
			t.Fatal("capacity exhausted early")
		}
	}
	if controller.TryTrackDeferredIngress("overflow") {
		t.Fatal("unbounded workers admitted")
	}
	controller.FinishDeferredIngress("same")
	if controller.DeferredIngressActive("same") || !controller.TryTrackDeferredIngress("overflow") {
		t.Fatal("finished worker did not release capacity")
	}
}
