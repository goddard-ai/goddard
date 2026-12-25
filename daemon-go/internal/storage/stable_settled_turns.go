package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A terminal runtime event and the cursor that consumed it commit together.
// The key includes the host incarnation, so a replacement cannot inherit
// another runtime's turn identities.
const stableSettledTurnsSchema = `CREATE TABLE IF NOT EXISTS go_stable_settled_turns (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL,
 turn_id TEXT NOT NULL, terminal_seq INTEGER NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,turn_id)
)`

// This association is recorded only when a runtime turn-start is actually
// projected into a product turn, alongside that projection and its cursor.
const stableRuntimeTurnProductsSchema = `CREATE TABLE IF NOT EXISTS go_stable_runtime_turn_products (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL,
 runtime_turn_id TEXT NOT NULL, product_turn_id TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,runtime_turn_id)
)`

func loadStableRuntimeTurnProducts(ctx context.Context, conn *sql.Conn, row StableLink) (map[string]string, error) {
	products := make(map[string]string)
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_runtime_turn_products')`).Scan(&exists); err != nil || !exists {
		return products, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT runtime_turn_id,product_turn_id FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var runtime, product string
		if err := rows.Scan(&runtime, &product); err != nil {
			return nil, err
		}
		runtime, err = wireuuid.Normalize(runtime)
		if err != nil {
			return nil, errors.New("invalid saved runtime turn identity")
		}
		product, err = wireuuid.Normalize(product)
		if err != nil {
			return nil, errors.New("invalid saved product turn identity")
		}
		if prior := products[runtime]; prior != "" && prior != product {
			return nil, errors.New("conflicting saved runtime turn associations")
		}
		products[runtime] = product
	}
	return products, rows.Err()
}

func recordStableRuntimeTurnProducts(ctx context.Context, conn *sql.Conn, row StableLink, products map[string]string) error {
	if len(products) == 0 {
		return nil
	}
	if _, err := conn.ExecContext(ctx, stableRuntimeTurnProductsSchema); err != nil {
		return err
	}
	for runtime, product := range products {
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_runtime_turn_products(task_id,runtime_instance,runtime_session_id,generation,runtime_turn_id,product_turn_id) VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, runtime, product); err != nil {
			return err
		}
		var saved string
		if err := conn.QueryRowContext(ctx, `SELECT product_turn_id FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, runtime).Scan(&saved); err != nil {
			return err
		}
		if saved != product {
			return errors.New("runtime turn is already associated with a different product turn")
		}
	}
	return nil
}

func loadStableSettledTurns(ctx context.Context, conn *sql.Conn, row StableLink) (map[string]bool, error) {
	turns := make(map[string]bool)
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_settled_turns')`).Scan(&exists); err != nil || !exists {
		return turns, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT turn_id FROM go_stable_settled_turns WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var turn string
		if err := rows.Scan(&turn); err != nil {
			return nil, err
		}
		turns[turn] = true
	}
	return turns, rows.Err()
}

func recordStableSettledTurns(ctx context.Context, conn *sql.Conn, row StableLink, events []StableResourceLifecycleEvent) error {
	for _, event := range events {
		if event.Kind != "turnCompleted" && event.Kind != "turnCancelled" {
			continue
		}
		if _, err := conn.ExecContext(ctx, stableSettledTurnsSchema); err != nil {
			return err
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_settled_turns(task_id,runtime_instance,runtime_session_id,generation,turn_id,terminal_seq) VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, event.TurnID, event.Sequence); err != nil {
			return err
		}
	}
	return nil
}
