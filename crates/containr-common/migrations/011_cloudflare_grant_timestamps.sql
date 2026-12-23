-- migration 008 stored grant times as sqlite's `YYYY-MM-DD HH:MM:SS`, which
-- the app cannot parse (it reads rfc 3339). every grant lookup then failed
-- and the domains behind it were dropped from the tunnel. the times are utc.

update cloudflare_domain_grants
set created_at = replace(created_at, ' ', 'T') || '+00:00'
where created_at like '____-__-__ __:__:__';
