CREATE TABLE `submitted_commits` (
	`project_id` text NOT NULL,
	`sha` text NOT NULL,
	`submitted_at` integer NOT NULL,
	`data` text NOT NULL,
	PRIMARY KEY(`project_id`, `sha`)
);
--> statement-breakpoint
CREATE INDEX `submitted_commits_by_time` ON `submitted_commits` (`submitted_at`);