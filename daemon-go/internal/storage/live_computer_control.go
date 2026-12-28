package storage

import (
	"context"
	"errors"
)

// CheckComputerControl enforces the Assistant restriction even when the
// Boss scheduler is offline and a session has reattached to its provider.
func (s *LiveSessions) CheckComputerControl(ctx context.Context, task string) error {
	var assistant bool
	err := s.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM boss_records WHERE collection='employees' AND json_extract(data,'$.sessionId')=? AND json_extract(data,'$.workGoal')='assistant')`, task).Scan(&assistant)
	if err != nil {
		return err
	}
	if assistant {
		return errors.New("an Assistant cannot change runtime permissions, approve elevated access, or use computer controls")
	}
	return nil
}
