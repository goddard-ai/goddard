-- Earlier checkpoint writes updated session_details without updating the
-- bounded transcript. Backfill only terminal checkpoints missing there.
CREATE TEMP TABLE checkpoint_index_backfill (
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    checkpoint TEXT NOT NULL,
    PRIMARY KEY (session_id, turn_id)
) WITHOUT ROWID;
--> statement-breakpoint
INSERT INTO checkpoint_index_backfill (session_id, turn_id, checkpoint)
SELECT indexed.session_id, indexed.turn_id, json_extract(saved.value, '$.checkpoint')
FROM session_details AS detail
CROSS JOIN json_each(
    CASE WHEN json_valid(detail.data) THEN detail.data ELSE '{}' END,
    '$.turns'
) AS saved
JOIN transcript_turns AS indexed
  ON indexed.session_id = detail.session_id
 AND indexed.turn_id = json_extract(saved.value, '$.id')
 AND indexed.turn_count = json_extract(saved.value, '$.turn_count')
WHERE json_extract(saved.value, '$.checkpoint.status') IN ('ready', 'unavailable')
  AND coalesce(json_extract(indexed.data, '$.checkpoint.status'), '') NOT IN ('ready', 'unavailable');
--> statement-breakpoint
UPDATE transcript_turns
SET data = json_set(transcript_turns.data, '$.checkpoint', json(backfill.checkpoint))
FROM checkpoint_index_backfill AS backfill
WHERE transcript_turns.session_id = backfill.session_id AND transcript_turns.turn_id = backfill.turn_id;
--> statement-breakpoint
UPDATE transcript_heads
SET revision = revision + 1
WHERE session_id IN (SELECT DISTINCT session_id FROM checkpoint_index_backfill);
--> statement-breakpoint
DROP TABLE checkpoint_index_backfill;
