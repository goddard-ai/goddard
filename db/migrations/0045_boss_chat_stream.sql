CREATE TABLE IF NOT EXISTS `boss_chat_appearances` (
	`boss_id` text NOT NULL,
	`id` text NOT NULL,
	`position` integer NOT NULL,
	`data` text NOT NULL,
	PRIMARY KEY(`boss_id`, `id`)
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS `boss_chat_order` ON `boss_chat_appearances` (`boss_id`,`position`);--> statement-breakpoint
CREATE TABLE IF NOT EXISTS `boss_chat_events` (
	`seq` integer PRIMARY KEY AUTOINCREMENT NOT NULL,
	`boss_id` text NOT NULL,
	`generation` integer NOT NULL,
	`kind` text NOT NULL,
	`subject_id` text NOT NULL,
	`data` text NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS `boss_chat_producer` ON `boss_chat_events` (`boss_id`,`kind`,`subject_id`);--> statement-breakpoint
CREATE INDEX IF NOT EXISTS `boss_chat_stream` ON `boss_chat_events` (`boss_id`,`generation`,`seq`);