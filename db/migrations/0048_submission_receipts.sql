CREATE TABLE `submission_receipts` (
	`session_id` text NOT NULL,
	`submission_id` text NOT NULL,
	PRIMARY KEY(`session_id`, `submission_id`),
	FOREIGN KEY (`session_id`) REFERENCES `sessions`(`id`) ON UPDATE no action ON DELETE cascade
);
