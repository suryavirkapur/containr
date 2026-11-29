-- grandfather services that existed before fallback resource limits.
-- the columns default to the post-upgrade behavior; the updates below mark
-- every row present when this migration runs as legacy. explicit limits kept
-- in the existing columns continue to win over either behavior.

alter table services
    add column legacy_no_default_limits integer not null default 0;
alter table services
    add column pids_limit text;

alter table managed_databases
    add column legacy_no_default_limits integer not null default 0;
alter table managed_databases
    add column pids_limit text;

alter table managed_queues
    add column legacy_no_default_limits integer not null default 0;
alter table managed_queues
    add column pids_limit text;

update services set legacy_no_default_limits = 1;
update managed_databases set legacy_no_default_limits = 1;
update managed_queues set legacy_no_default_limits = 1;
