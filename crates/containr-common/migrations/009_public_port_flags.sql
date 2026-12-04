-- explicit public markers for host-published ports.
--
-- every mapping present before this migration was historically published on
-- all interfaces by docker, so those rows are marked public. ports created
-- after this migration default to loopback unless the operator opts in.

alter table managed_databases
    add column external_port_public integer not null default 0;
alter table managed_databases
    add column proxy_external_port_public integer not null default 0;
alter table managed_queues
    add column external_port_public integer not null default 0;

update managed_databases
set external_port_public = 1
where external_port is not null;

update managed_databases
set proxy_external_port_public = 1
where proxy_external_port is not null;

update managed_queues
set external_port_public = 1
where external_port is not null;

-- app port mappings live in a json array. json_patch writes an explicit
-- boolean true while preserving the host/container/protocol fields and order.
update services
set port_mappings = (
    select json_group_array(json_patch(json_each.value, '{"public":true}'))
    from json_each(services.port_mappings)
)
where json_valid(port_mappings)
  and port_mappings <> '[]';
