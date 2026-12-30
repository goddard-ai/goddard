ALTER TABLE `sessions` ADD `agent_created` integer DEFAULT false NOT NULL;
--> statement-breakpoint
UPDATE `sessions` SET `agent_created` = 1 WHERE `spawn_group_root` IS NOT NULL;
