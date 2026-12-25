package runtimeipc

import (
	"encoding/json"
	"errors"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SteerAction encodes the host's experimental steer command. Callers must
// negotiate support and persist the command and its exact input before send.
func SteerAction(deliveryID, turnID, input string) (json.RawMessage, error) {
	for _, value := range []string{deliveryID, turnID} {
		id, err := wireuuid.Normalize(value)
		if err != nil || id != value || id == "00000000-0000-0000-0000-000000000000" {
			return nil, errors.New("invalid runtime steer identity")
		}
	}
	if !utf8.ValidString(input) {
		return nil, errors.New("invalid runtime steer input")
	}
	return json.Marshal(struct {
		Op         string `json:"op"`
		DeliveryID string `json:"deliveryId"`
		TurnID     string `json:"turnId"`
		Input      string `json:"input"`
	}{"steer", deliveryID, turnID, input})
}
