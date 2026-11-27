-- tenancy-aware cloudflare domain grants, dns record ownership, and
-- per-hostname takeover approval

create table if not exists cloudflare_domain_grants (
    id text primary key,
    owner_id text not null,
    -- a domain or zone suffix; exact matches and subdomains are allowed
    domain text not null,
    created_by text,
    created_at text not null,
    foreign key (owner_id) references users(id) on delete cascade,
    foreign key (created_by) references users(id) on delete set null,
    unique (owner_id, domain)
);

create index if not exists cloudflare_domain_grants_owner_idx
    on cloudflare_domain_grants (owner_id);

-- dns record ids containr created or adopted. this is bookkeeping rather
-- than a relational invariant: rows intentionally outlive services so a
-- removed service's dns can still be cleaned up safely.
create table if not exists cloudflare_dns_records (
    hostname text not null,
    zone_id text not null,
    record_id text not null,
    service_id text not null,
    owner_id text not null,
    created_at text not null,
    updated_at text not null,
    primary key (hostname, record_id)
);

create index if not exists cloudflare_dns_records_hostname_idx
    on cloudflare_dns_records (hostname);
create index if not exists cloudflare_dns_records_service_idx
    on cloudflare_dns_records (service_id);

-- exact-hostname approval to overwrite pre-existing foreign dns records.
-- rows are consumed once the hostname reaches the containr-managed state.
create table if not exists cloudflare_takeover_grants (
    id text primary key,
    hostname text not null,
    owner_id text not null,
    created_by text,
    created_at text not null,
    foreign key (owner_id) references users(id) on delete cascade,
    foreign key (created_by) references users(id) on delete set null,
    unique (owner_id, hostname)
);

create index if not exists cloudflare_takeover_grants_owner_idx
    on cloudflare_takeover_grants (owner_id);

-- production upgrade path: hostnames already configured for cloudflare are
-- treated as allowed for the app owner. grants are exact hostnames rather
-- than whole zones, so the upgrade does not widen anyone's authority.
insert or ignore into cloudflare_domain_grants (
    id,
    owner_id,
    domain,
    created_by,
    created_at
)
select
    lower(hex(randomblob(4))) || '-' ||
        lower(hex(randomblob(2))) || '-' ||
        lower(hex(randomblob(2))) || '-' ||
        lower(hex(randomblob(2))) || '-' ||
        lower(hex(randomblob(6))),
    apps.owner_id,
    trim(lower(trim(json_each.value)), '.'),
    null,
    datetime('now')
from services
join apps on apps.id = services.app_id
join json_each(services.cloudflare_domains)
where trim(json_each.value) <> ''
  and trim(lower(trim(json_each.value)), '.') <> '';
