ALTER TABLE `transcript_heads` ADD `session_header` text;
--> statement-breakpoint
UPDATE transcript_heads
SET session_header = (
    SELECT json_remove(data, '$.messages', '$.transcript_blocks', '$.turns', '$.queued_messages')
    FROM session_details
    WHERE session_id = transcript_heads.session_id AND json_valid(data)
);
