package runtimeipc

import (
	"encoding/json"
	"testing"
)

func TestSteerActionPreservesInputAndIdentities(t *testing.T) {
	const delivery = "10000000-0000-4000-8000-000000000001"
	const turn = "10000000-0000-4000-8000-000000000002"
	input := " line one\n\"two\" 雪 "
	raw, err := SteerAction(delivery, turn, input)
	if err != nil {
		t.Fatal(err)
	}
	var got struct{ Op, DeliveryID, TurnID, Input string }
	if json.Unmarshal(raw, &got) != nil || got.Op != "steer" || got.DeliveryID != delivery || got.TurnID != turn || got.Input != input {
		t.Fatal("steer action did not preserve its input and identities")
	}
	for _, ids := range [][2]string{{"00000000-0000-0000-0000-000000000000", turn}, {delivery, "bad"}, {"10000000000040008000000000000001", turn}} {
		if _, err = SteerAction(ids[0], ids[1], input); err == nil {
			t.Fatal("invalid steer identity accepted")
		}
	}
	if _, err = SteerAction(delivery, turn, string([]byte{0xff})); err == nil {
		t.Fatal("invalid UTF-8 accepted")
	}
}
