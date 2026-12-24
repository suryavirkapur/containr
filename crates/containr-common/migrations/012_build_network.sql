-- let a service's dockerfile RUN steps use the network. builds stay isolated
-- unless the owner turns this on
alter table services
    add column build_network integer not null default 0;
