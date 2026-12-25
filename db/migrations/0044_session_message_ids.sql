PRAGMA foreign_keys=OFF;--> statement-breakpoint
CREATE TABLE `__new_messages` (
	`id` text NOT NULL,
	`session_id` text NOT NULL,
	`turn_id` text,
	`position` integer NOT NULL,
	`role` text NOT NULL,
	`content` text NOT NULL,
	`display_content` text,
	`notice` text,
	`attachments` text DEFAULT '[]' NOT NULL,
	`atoms` text DEFAULT '[]' NOT NULL,
	`created_at` integer NOT NULL,
	`streaming` integer NOT NULL,
	`sent_by_task` text,
	`context_mark` text,
	`report_trigger` text,
	`reference_context` text,
	`provider_item_id` text,
	`hidden` integer DEFAULT false NOT NULL,
	PRIMARY KEY(`session_id`, `id`)
);
--> statement-breakpoint
INSERT INTO `__new_messages`("id", "session_id", "turn_id", "position", "role", "content", "display_content", "notice", "attachments", "atoms", "created_at", "streaming", "sent_by_task", "context_mark", "report_trigger", "reference_context", "provider_item_id", "hidden") SELECT "id", "session_id", "turn_id", "position", "role", "content", "display_content", "notice", "attachments", "atoms", "created_at", "streaming", "sent_by_task", "context_mark", "report_trigger", "reference_context", "provider_item_id", "hidden" FROM `messages`;--> statement-breakpoint
DROP TABLE `messages`;--> statement-breakpoint
ALTER TABLE `__new_messages` RENAME TO `messages`;--> statement-breakpoint
PRAGMA foreign_keys=ON;--> statement-breakpoint
CREATE INDEX `messages_by_session` ON `messages` (`session_id`,`position`);--> statement-breakpoint
CREATE INDEX `messages_by_visible_prompt` ON `messages` (`session_id`,`position`) WHERE role = 'user' AND hidden = 0;