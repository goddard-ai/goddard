CREATE TABLE `session_detail_chunks` (
	`session_id` text NOT NULL,
	`field` text NOT NULL,
	`position` integer NOT NULL,
	`data` text NOT NULL,
	PRIMARY KEY(`session_id`, `field`, `position`)
);
--> statement-breakpoint
ALTER TABLE `session_details` ADD `block_bytes` integer DEFAULT 0 NOT NULL;--> statement-breakpoint
ALTER TABLE `session_details` ADD `turn_bytes` integer DEFAULT 0 NOT NULL;