# Changelog

changelog
=========

0.1.20-alpha (2026-12-24)
- fix dockerfile builds that download packages (`npm ci`, `apt-get install`): 0.1.18 cut every build off from the network. services now have a "Network access during builds" setting (`build_network` in the api). it's off by default, so turn it on for each service that needs it
- the build log says when a build has no network access

0.1.19-alpha (2026-12-24)
- fix upgrades from 0.1.17 or earlier taking cloudflare tunnel domains offline: the approvals 0.1.18 created for existing domains had times containr couldn't read, so every domain was dropped from the tunnel and its dns record deleted
- a database error while syncing cloudflare now leaves the tunnel and its dns records as they are

0.1.18-alpha (2026-12-24)
- update system and website: `https://containr.svk77.com/install.sh` now serves the installer, a cloudflare worker publishes a cached normalized release feed, containr checks that feed before falling back to github, caches periodic update status for the admin sidebar, and can optionally auto-install when no deployment is running. releases can carry ML-DSA-65 signatures (`release-keygen` / `release-sign`, verified by the updater once the production public key is embedded); sha256 verification remains mandatory and install.sh keeps its posix sha256 check. see docs/updates.md
- post-quantum tls hardening: rustls now prefers hybrid x25519mlkem768 key exchange (rustcrypto ml-kem-768 + ring x25519) with classical fallbacks, aes-128 tls cipher suites are disabled, new internal jwts use hs512 while accepting unexpired hs256 tokens, and `/api/system/info` plus the server page report the enabled key-exchange groups. honest limits remain for certificate signatures, github rs256/hmac contracts, classical-only peers, and the aws-sdk rustfs https client; see docs/security/post-quantum.md
- cloudflare tunnel support: connect a cloudflare account in settings → cloudflare, then mark any custom domain for tunnel routing in a service's networking tab. containr creates and manages a remotely-configured tunnel, runs `cloudflared` locally, writes proxied dns records, and drops public :80/:443 on the host firewall (nftables) once every public ingress is tunnel-fronted. cloudflare-fronted domains get https at the edge instead of a local let's encrypt certificate and refuse direct requests. see docs/cloudflare.md
- mcp server at `/mcp` (streamable http): ai assistants like claude code, cursor and vs code can manage services, deployments, logs, env vars, domains, storage, containers, projects, registries and server settings. tools are generated from the openapi document, so new endpoints show up automatically, and `api_request` covers anything else. see docs/mcp.md
- api tokens (`ctr_…`): revocable, optionally read-only or expiring, and stored only as hashes. they work for the rest api and mcp, but can't mint other tokens or change passwords
- new "MCP & API" page with the endpoint url, copyable client snippets, token management and a searchable tool list
- `POST /api/containers/{id}/exec` (and the `exec_command` tool) runs a one-off shell command in a container and returns its exit code, stdout and stderr

0.1.17-alpha (2026-10-08)
- link github to an existing account from settings → account (and unlink it again, once the account has a password); github sign-in and linking only show up when the server has a github oauth app configured
- github sign-in refreshes the stored github username, so renamed accounts stay current

0.1.16-alpha (2026-10-07)
- rebuilt the web ui as a modern control panel: light and dark themes, overview dashboard, command palette (cmd+k), breadcrumbs, mobile navigation drawer, toasts and confirm dialogs
- one-click apps: catalog of 56 preconfigured apps (wordpress, ghost, n8n, uptime kuma, nextcloud, vaultwarden, metabase, open webui, ...) deployed as projects with databases, volumes and generated secrets
- new deploy methods: tarball upload, pasted dockerfile, image redeploy, plus `containr-cmd services deploy` with `--upload` and `--dockerfile`
- per-service http basic auth enforced by the proxy, host port mappings, notes, and admin-only host path volumes
- shared volumes: a mount marked `shared` is one directory for every service in the project that mounts the same name. turning sharing on moves the volume's data into the shared one, turning it off keeps a copy
- one-click kanidm (identity management with oauth2/oidc, passkeys and ldap): a one-shot worker creates its internal tls certificate in a shared volume and caddy forwards http to kanidm's https port
- config files: a service can have files containr writes and mounts read-only (`files` in the api, "Config files" on the storage tab), so apps get real config files instead of shell tricks
- one-click ory kratos, hydra (with kratos login and the ory ui for consent), keto and oathkeeper in a new identity category
- the one-click catalog is split into modules with shared helpers (caddy path router, one-shot jobs, shared volumes, config files) and a `pnpm test` check that every app expands to a valid stack; docs/one-click-apps.md explains how to add apps
- updates: the server page checks github releases and installs a newer containr in place (checksum-verified, previous binary kept as `containr.previous`); a release workflow publishes linux amd64 and arm64 binaries for `v*` tags
- install.sh installs or updates containr from github releases on any linux server: it writes a config with random secrets and sets up the service for systemd, openrc, runit, dinit or sysvinit (`containr service install|restart`)
- release binaries are fully static (musl, mimalloc) and run on any x86-64 or arm64 linux
- dropped openssl: the proxy terminates tls with rustls (pingora 0.9) and every tls client uses rustls with ring; git deploys run the system `git` instead of libgit2, so servers that deploy from git need git installed
- updated all rust and web dependencies to their latest versions (pingora 0.9, bollard 0.21, utoipa 6, tower-http 0.7, typescript 7, vite 8, solid router 1.0, ...)
- per-service metrics (cpu, memory, network, disk io) and a monitoring page with live host charts
- server page: system info, docker disk usage, cleanup of unused images, build cache and stopped containers, database backup download
- container registries per user, used automatically when pulling private images
- web console (shell into containers) and a volume file browser with upload, download and delete
- projects api: list and rename projects; add services to an existing project; multi-service stacks
- accounts: change password, remove users
- docker calls behind system info, disk usage and metrics now time out instead of hanging the api
- services api returns the generated `service-xxxxx.<base_domain>` url in `default_urls` again, so the ui shows where public services are reachable
- proxy shuts down within ~10s on sigterm instead of waiting out pingora's 300s grace period (the systemd unit kills after 15s)
- fixed sidebar navigation icons disappearing after opening the command palette or mobile drawer
- volumes now behave like docker named volumes: an empty volume gets the image's files and ownership on first deploy, so apps that run as a non-root user (grafana, n8n, prometheus, pgadmin, rustfs, ...) can write their data
- deploys fall back to the local image when a pull fails (docker hub rate limits, registry outages) instead of failing
- `[[proxy.external_routes]]` in the config serves a domain (with automatic https) for an upstream outside containr, e.g. a docker compose stack
- github repo urls match case-insensitively, so private org repos clone and push webhooks find their app when the stored url's case differs (e.g. `znskr` vs `Znskr`)
- on startup, apps and databases recorded as running whose containers are gone get redeployed or started again
- a service's deployment history shows builds that are in progress or failed before starting containers
- environment tab: an eye button shows the real value of secret variables (fetched on demand from `POST /api/services/{id}/env/reveal`, owner only, logged); before, secrets only ever showed `********`
- containr login for services: under Networking → Access, a service can require a containr account (only its owner, or anyone on the server) instead of being public or using basic auth. visitors sign in to containr once and are sent back; the proxy then keeps them signed in on that domain with an httponly cookie for 12 hours. meant for browser dashboards like adminer or grafana; scripts and api clients get a 401
- signing in again after a session expires returns you to the page you were on
- deploys with managed volumes failed when containr ran with a relative data dir (the default `./data`): docker rejects relative bind mount sources. the data dir and mount paths are now absolute
- proxy merges http/2 split `cookie` headers into one before forwarding, so session logins work in browsers (apps saw `a=1, b=2` and lost every cookie after the first; adminer logins silently failed)
- proxy sends `X-Forwarded-Proto`, `X-Forwarded-Host` (with the port, when not the default), `X-Forwarded-For` and `X-Real-IP` to apps
- proxy: requests under `/.well-known/acme-challenge/` no longer skip http basic auth unless they match an active challenge
- proxy: http to https redirects use 308, so form posts keep their method and body
- services published on a host port show "Public TCP <ip>:<port>" instead of "Private service"
- services list shows a loading state instead of "Deploy your first service" before the first load finishes
- deleting an app removes its proxy routes right away instead of leaving them mapped until restart
- one-click apps: replaced minio (no longer published on docker hub) with rustfs; updated default versions for ghost 6, nextcloud 35, gitea, forgejo 16, meilisearch v1, registry 3 and uptime kuma 2
- one-click apps: ghost, nextcloud, baserow and vaultwarden require a domain; n8n works over the generated plain-http url; the regenerate button keeps the secret format (e.g. laravel `base64:` keys)

0.1.18-alpha - 2026-03-21
- full ui overhaul: replaced all ad-hoc tailwind utility strings with a design system of cr-* classes (cr-btn, cr-input, cr-panel, cr-table, cr-badge, cr-chip, cr-nav-item, cr-tab, cr-project-card)
- switched font to geist sans + geist mono from npm package (self-hosted woff2 files, no cdn dependency)
- set border-radius to 0 everywhere (--radius: 0px), dark-first color tokens only
- removed top header entirely; sidebar now owns all navigation (brand, nav links, new service button, logout)
- simplified sidebar: no collapse, no theme toggle, fixed 220px width with left-border active indicator
- remade services page as render-style projects + table: network group cards at top (click to filter), clean 5-column table below (name, status, project, endpoint, updated); removed status/kind filter dropdowns and createservicecard banner
- remade service-detail page: removed stat cards and container ids; header shows name + status badge inline; tabs are networking / app configs / deployment / logs
- networking tab: added "move to project" section (change group_id via updateservice api), per-domain https toggles, clickable default url
- app configs tab: inline add-row for env vars (+ cancel), bulk-edit mode toggle, replicas field, auto-deploy/webhooks section
- deployment tab: deploy form + port info + version history accordions with expand/collapse row, inline build log streaming per deployment
- logs tab: full-height logviewer panel
- rebuilt plain.tsx, statusbadge.tsx, tabs.tsx with new design system classes
- rewrote login.tsx to use publicsell + cr-* form classes

0.1.17-alpha - 2026-03-21
- deployments tab: each row is now an accordion — click to expand inline metadata grid (status, created, started, finished, commit sha), action buttons (rollback, reconnect logs), and scrollable build log panel inside the row
- service summary: endpoint for managed services (postgres, redis, rabbitmq, etc.) is now hidden behind a blur/reveal toggle instead of displayed in plaintext

0.1.16-alpha - 2026-03-20
- overhaul dashboard ui to dark-first minimalist design using Geist font, radius 0, and a flat border-centric palette
- rename "HTTP Settings" to "Networking Settings" in service-detail
- add per-domain http/https enable toggles in networking settings tab; settings persist as CONTAINR_DOMAIN_CONFIG env var for the proxy to consume
- add network group selector in networking settings tab
- make service endpoint and domain names clickable links throughout services list and service detail
- remove all displays of internal ids (service id, container id, deployment id) from every ui surface
- simplify services list to flat table-style rows grouped by network boundary with inline filter bar (no stat cards)
- simplify service creation flow to two-section list layout replacing card grid
- simplify sidebar to fixed 208px with text-only nav, no icons, no collapsing
- clean up shell layout to match new sidebar width
- fix theme context to default dark mode using .light class toggle instead of .dark
- fix nested button html warning in deployments tab by converting outer row to a div

0.1.15-alpha - 2026-03-11
- redesign entire dashboard to use Shadcn-style UI components with Tailwind CSS v4, supporting dynamic Light and Dark modes.
- flatten dashboard hierarchy and routing away from `/projects` towards a unified `/services` view.
- replace legacy css classes with tailwind utility classes across all pages and components.
- created prd.txt to outline the hybrid render/caprover model with network-only groups
- created agent.txt to maintain current context and architectural rules
- refactor service creation flow into step-by-step render-style pipeline with dedicated routing
- replace monolithic `/services/new` modal with isolated repository and template configure pages
- redesign services dashboard to remove legacy launch cards and tidy the unified inventory table
- add global dropdown to app layout for quick service creation links
- fix container terminal missing xterm addon dependencies
- fix biome.json to properly parse the new v4 tailwindcss directives


0.1.14-alpha - 2026-03-10
- unify the dashboard around `/services`, `/services/new`, and
  `/services/:id`, replacing the sidebar’s split database/queue list entry
  model with one service inventory, one create flow, and one primary detail
  route for repository-backed and template-backed services
- add `post /api/services` in `crates/containr-api/src/handlers/services.rs`
  so repository deployments and template launches share one creation payload,
  then regenerate the checked-in openapi schema and typed web client for the
  new contract
- add the new Solid pages `web/src/pages/services.tsx` and
  `web/src/pages/service-detail.tsx`, switch root routing to the unified
  service inventory, and move the create page in `web/src/pages/NewApp.tsx`
  to `source = git_repository | template` instead of legacy
  `kind=database|queue` deep links
- render connection values, environment values, and logs through the unified
  service detail page so databases now use the same `/api/services/{id}/logs`
  tailer path as repository-backed services while legacy specialized routes
  remain reachable for advanced controls
- verify with:
  `cargo test -p containr-api --features skip-web-build`
  `cargo test -p containr --features openapi-only --bin openapi`
  `pnpm --dir web run generate`
  `pnpm --dir web exec tsc --noEmit`
  `pnpm --dir web build`

0.1.14-alpha - 2026-03-10
- expand `scripts/e2e-services.sh` into a full docker-backed `containrctl`
  sweep that exercises config/auth, projects, services, databases, queues,
  containers, and system commands against a disposable local server
- fix rollback correctness by storing an `app_snapshot` on deployments and
  making the runtime deploy from that snapshot, so rollback restores the prior
  service spec instead of only reusing old image artifacts
- make docker bridge network creation resilient on saturated hosts by falling
  back to an explicit free `10.x.x.0/24` subnet when docker reports exhausted
  predefined address pools, and return real errors instead of silently
  ignoring failed standalone network creation in the database/queue managers
- update the `containers list` harness lookup to follow the current api
  payload shape (`resource_id` + label) rather than an old `service_id` field
- verify with:
  `scripts/e2e-services.sh`
  `cargo test -p containr-runtime`
  `cargo test -p containrctl`

0.1.14-alpha - 2026-03-10
- split `containrctl` into its own workspace crate at `crates/containrctl`,
  move the client-only `api_client` and `client_config` modules there, and
  remove the extra `containrctl` bin target from `crates/containr`
- update install/release docs so cargo installation targets the explicit
  `containr` and `containrctl` packages after the crate split
- drop the unused legacy sqlite backend implementation in
  `crates/containr-common/src/sqlite_relational.rs` and move the metadata
  store to a single sqlite/sqlx path with embedded migrations under
  `crates/containr-common/sqlx_migrations/`
- replace the old backend-selection config model with sqlite-only metadata
  config plus explicit `[cache]` and `[logging]` sections, and make the main
  binary normalize default paths under the chosen data directory
- run sqlite metadata through a dedicated internal tokio runtime so the
  current synchronous `Database` api can safely drive async sqlx queries from
  both plain tests and async axum/runtime call sites
- add append-only daily rotated tracing logs in `crates/containr/src/logging.rs`
  and a background retention cleanup task keyed off `logging.retention_days`
- move oauth state storage from an in-memory dashmap to a sled-backed cache in
  `crates/containr-api/src/cache.rs` and `crates/containr-api/src/state.rs`
- remove deployment-log legacy fallbacks from the api websocket/http handlers
  so deployment logs now come only from the dedicated deployment log store
- extend `/api/settings` and `web/src/pages/Settings.tsx` with log directory
  visibility and log retention control, regenerate the openapi schema/client,
  and update shipped config/docs/install text to the sqlite/cache/logging
  layout
- verify with:
  `cargo test -p containr-common`
  `cargo test -p containr-api --features skip-web-build`
  `cargo test -p containr-runtime`
  `cargo test -p containr --features openapi-only`
  `pnpm --dir web build`

0.1.14-alpha - 2026-03-10
- fix managed PostgreSQL startup for version 18+ by switching the runtime to a
  version-aware mount layout, setting `PGDATA` explicitly, and updating PITR
  helpers to use the computed data directory instead of hard-coded legacy
  `/var/lib/postgresql/data` paths
- persist `starting` status before database start/restart operations in both
  the database-specific and unified service handlers, so overlapping requests
  now return a clean conflict instead of deleting in-flight containers and
  surfacing misleading Docker inspect 404 errors
- add a real Docker regression test in
  `crates/containr-runtime/tests/integration.rs` that boots `postgres:18`
  through `DatabaseManager`, proving the new data layout works end to end
- rebuild `web/src/pages/Databases.tsx` onto the shared Solid UI primitives
  (`Card`, `Badge`, `Alert`, `Button`, `EmptyState`, `PageHeader`) so the
  database inventory page now follows the current light/dark theme system and
  exposes clearer action feedback for start, stop, restart, copy, and delete

0.1.14-alpha - 2026-03-09
- fix the shadcn sidebar primitives to use theme palette vars for the sidebar
  surface instead of a hard-coded dark rgba background, so light mode now
  actually renders a light sidebar
- move the dashboard appearance controls out of the sidebar and into
  `web/src/pages/Settings.tsx`, and add explicit light/dark mode switching
  alongside accent and corner controls
- extend `web/src/context/ThemeContext.tsx` with persistent `colorMode`
  support so the dashboard now applies both dark and light palettes through
  shared css variables instead of assuming one hard-coded dark shell
- fix app-service container startup failures that surfaced as
  `sethostname: invalid argument` by sanitizing and truncating the Linux
  hostname derived from the container id in
  `crates/containr-runtime/src/docker.rs`
- add a Docker-backed runtime regression test that starts a container whose id
  is valid for Docker naming but invalid for Linux hostnames, proving the
  sanitized-hostname path works against a real Docker daemon
- refactor `web/src/pages/AppDetail.tsx` into three url-backed tabs
  (`overview`, `services`, `activity`) so the project detail page no longer
  renders as one long stack and tab selection survives reloads and deep links
- sync the project detail page url state with the selected tab, selected
  service, and selected container, and move live websocket logs behind the
  `activity` tab so that log streaming only attaches when that section is open
- fix the remaining project-detail frontend crash by restoring the missing
  `Badge` import in `web/src/pages/AppDetail.tsx`
- add a canonical `/api/services` surface that lists app services, managed
  databases, and managed queues through one backend inventory model with
  shared status, network, grouping, and lifecycle metadata
- add unified service lifecycle handlers plus `containrctl services` commands
  for list/get/logs/start/stop/restart/delete, including app-service runtime
  control without forcing a full project redeploy
- add `crates/containr-runtime/src/app_service_manager.rs` so single deployed
  app services can be started, stopped, restarted, and tailed through the same
  docker runtime logic outside the deployment worker
- add `scripts/e2e-services.sh`, a checked-in docker-backed backend harness
  that validates deploy, wildcard routing, unified service inventory, app and
  managed-service lifecycle, public ports, grouped valkey reachability, and
  teardown cleanup end to end
- change the default `containrctl` instance url to `http://127.0.0.1:2077`
  and update readme/install/configuration/quickstart docs to match the current
  service-centric cli and api defaults
- make the service group the docker network boundary for backend runtime:
  grouped managed services now join the project network, ungrouped managed
  services get their own private `containr-svc-*` network, and group deletion
  now tears down grouped managed services before removing the project network
- promote qdrant and mariadb to first-class managed database types in the api
  and cli, and expose normalized `service_type`, `group_id`, `network_name`,
  `public_ip`, and public connection metadata in managed service responses
- add embedded sqlite migration files plus an in-binary migration runner so
  schema creation no longer lives in a single inline sql batch
- add `containrctl` support for `groups` as a projects alias, managed-service
  group filters, database public exposure, postgres pitr toggling, postgres
  pgdog toggling, and queue public exposure
- add `containrctl databases base-backup`, `restore-point`, and `recover`
  commands so postgres pitr flows can be exercised without dropping to raw
  http calls
- extend `scripts/e2e-services.sh` with live postgres and pgdog coverage for
  direct access, proxy access, base backups, restore points, recovery, public
  postgres ports, and the invariant that each postgres service keeps exactly
  one pgdog frontend across restarts
- fix postgres pitr recovery after live testing by normalizing base-backup
  permissions so the host-side recovery flow can read container-created backup
  directories instead of failing with `permission denied`
- fix postgres restore-point recovery by forcing a wal switch and copying the
  live `pg_wal` segment files into the mounted local archive before stop and
  restore, and normalize the copied wal permissions so recovery can actually
  read those files instead of failing with `permission denied`
- refactor `crates/containr-runtime/src/database_manager.rs` by moving the
  postgres pitr backup, restore, wal sync, and recovery helpers into
  `crates/containr-runtime/src/database_manager/pitr.rs` so runtime container
  lifecycle code is separated from the postgres recovery flow
- refactor `crates/containr/src/client.rs` so repeated resource list/get/logs/
  start/stop/restart/delete path handling for services, databases, and queues
  now flows through shared helper functions instead of duplicating the same
  string-building logic in each command matcher
- raise the default `containrctl` request timeout to 180 seconds so postgres
  recovery and other long-running control-plane actions do not fail client-side
  while the server is still doing valid work
- change the default api port from `3000` to `2077`, expose dashboard/base
  domain details through settings, and update the example config, install
  script, install docs, and readme for the new defaults and wildcard routing
- fix qdrant provisioning by removing the broken image health probe that left
  healthy qdrant containers stuck in failed create flows
- live-test the new backend model against real docker: same-group valkey
  access succeeded with `PONG`, cross-group access failed by dns isolation,
  qdrant public http access worked, mariadb public tcp access worked, postgres
  pgdog access worked, and wildcard service subdomains routed through the proxy
- note one remaining rough edge: `containrctl databases list --group-id ...`
  returns `404` after the referenced group has been deleted because the filter
  validates that the target group still exists
- add image-only project deployments via `deployment_source = none`, plus
  rust cron-job scheduling for `cron_job` services without source checkout
- narrow the first-class managed service surface to postgres, redis, and
  rabbitmq in the api and cli
- expand `containrctl` with toml-based project apply/deploy/rollback/delete
  flows plus managed database and queue lifecycle commands
- fix rollback for multi-service image deployments by accepting per-service
  image artifacts instead of requiring a single top-level deployment image id
- mark superseded deployments as `stopped` after successful rollouts so
  deployment history matches the actual docker state
- enforce redis passwords in valkey containers with an explicit
  `valkey-server --requirepass ...` startup command
- make managed database logs return bounded output instead of hanging forever
  by accidentally following the docker log stream
- update database roundtrip tests to assert the current service-first routing
  model instead of deprecated project-level domain behavior
- make sqlite the default metadata backend in generated config, examples, and docs while keeping sled available as an opt-in backend
- add a dedicated vps install script that installs docker from the official apt repository, downloads the latest containr release, writes production config, and installs the systemd service
- add a `gh` release script that builds release assets, packages `containr` and `containrctl`, and publishes a prerelease from the current version
- update the readme and deployment docs to use the current `suryavirkapur/containr` repository, release assets, and client cli workflow
- move the dashboard homepage to the unified `/api/services` inventory so the
  landing page now shows app services, managed databases, and managed queues
  together instead of only project-scoped app services
- add homepage quick-create tiles for web services, private services,
  background workers, cron jobs, postgres, valkey, mariadb, qdrant, and
  rabbitmq so service creation is visible from `/` instead of buried in menus
- let `web/src/pages/NewApp.tsx` honor `?service_type=` presets, including
  cron jobs, so dashboard quick-create links open the app-service form with the
  requested runtime shape already selected
- let `web/src/pages/Databases.tsx` and `web/src/pages/Queues.tsx` honor
  `?create=1&type=...` so the homepage can deep-link directly into the correct
  managed-service create flow
- fix the database create form to submit `redis` for valkey instead of the
  unsupported `valkey` value, and remove the stale unsupported `nats` option
  from the queue create ui
- fix the existing `web/src/pages/AppDetail.tsx` jsx tree mismatch so the
  solid/vite frontend now builds successfully again
- regroup the dashboard inventory by service group so `/` now renders services
  inside their project/group boundary instead of one flat cross-instance list,
  with standalone services isolated into their own sections
- add frontend restart controls directly to the grouped service inventory on
  the dashboard so operators can restart any listed service without opening a
  detail page first
- replace the old dashboard quick-create deep links to database/queue modals
  with one unified full-page create flow at `/projects/new` for app services,
  managed databases, and managed queues
- extend `web/src/pages/NewApp.tsx` into a multi-mode service creator that can
  create app services, managed databases, and rabbitmq queues, and lets
  managed services attach to an existing group or stay standalone
- change `web/src/pages/Databases.tsx` and `web/src/pages/Queues.tsx` so they
  no longer own modal create flows; they now link creation into the shared
  `/projects/new` interface and expose restart actions from the list pages
- fix `/projects/new` query presets so links like
  `?kind=app&service_type=background_worker` only seed the initial selection
  instead of locking the page and preventing the user from switching to a
  different service type afterwards
- activate the existing frontend theme context at the app root, switch the
  default shell theme away from purple to a sharper blue preset, and expose a
  top-left style control for sharp vs rounded corners plus accent selection
- replace the old top navigation shell with a proper sidebar layout in
  `web/src/components/Layout.tsx`, including active-route highlighting, a
  mobile drawer, and a sidebar structure closer to shadcn-style app shells
- make the shared frontend ui primitives respect the active radius token so the
  shell style switch visibly changes cards, buttons, badges, inputs, alerts,
  and tab controls instead of staying globally square
- add reusable sidebar primitives in `web/src/components/ui/Sidebar.tsx` and
  refactor the dashboard shell onto those components so the navigation layout
  follows one clearer sidebar api instead of keeping the structure ad hoc
- make `/projects/new` option cards, repository picker rows, and the managed
  group selector respect the active radius token so the theme switch now
  affects the actual service-creation flow instead of only the shared controls
- add a global `select` and `textarea` radius bridge in `web/src/index.css`
  so older pages with raw form controls also respond to the sharp vs rounded
  theme switch
- remove the duplicate app-service type chooser from the `/projects/new`
  service-definition form by letting `web/src/components/ServiceForm.tsx`
  hide its internal type picker when the page-level runtime selector already
  owns that choice
- align `web/src/components/ServiceForm.tsx` with the current app model by
  teaching it about `cron_job` alongside web/private/worker behavior so the
  shared service editor no longer lags the page-level create flow
- fix `web/src/pages/AppDetail.tsx` so project detail status is no longer
  hard-coded or inferred from stale app-era heuristics; the page now reads
  `/api/services` for app-service runtime status and shows real running,
  partial, stopped, failed, or deploying state in the header and service cards
- update the project detail page to count cron services alongside web/private/
  worker services, expose per-service runtime instance counts, and stop
  labeling desired replica counts as "running slots"
- verify against copied prod metadata that project
  `32a2e361-2e6c-473d-ab01-f1827188282b` had a failed deployment
  (`fcb479a4-d833-426f-bbd9-17caedb7daa0`) rather than an active deployment,
  so the page issue was a frontend truthfulness bug
- harden `web/src/pages/AppDetail.tsx` with explicit resource error messages
  and a route-level error boundary so the project page no longer fails silently
  into a blank or apparently endless-loading state if one of its render paths
  or data requests breaks

0.1.13-alpha - 2026-03-09
- add first-class `containr` subcommands for docker socket checks, long-lived api key generation, and systemd unit generation
- add a separate `containrctl` rust client binary with persisted instance config under `$HOME/.containr/config.toml`
- store remote client settings as toml with active instance selection, instance id, url, token/api key, timeout, and tls verification
- make generated api keys reusable as bearer credentials in the client cli, and document the sled lock requirement when generating keys offline
- add rust tests for client config persistence, systemd unit rendering, and api key token generation

0.1.12-alpha - 2026-03-09
- redesign the project creation flow into a render-style single-service-first page with pre-selected web service type, explicit "expose to web" checkbox, collapsed advanced settings, and a simplified "create and deploy" action
- rename user-facing "group" terminology to "services" across the dashboard header, navigation, empty state, and creation page
- collapse build settings, runtime configuration, and environment variables into an expandable advanced section during service creation instead of showing them in multi-tab service forms
- tear down app service containers, remove the per-app docker network and mount roots, and send an explicit proxy route removal before deleting app metadata so project deletion no longer leaves live traffic behind

0.1.11-alpha - 2026-03-09
- add first-class render-style service types (`web_service`, `private_service`, and `background_worker`) to the shared project model, sqlite persistence, api schema, generated client, deployment worker, and project forms
- rebuild project creation around a render-style source-first flow with explicit service-type cards, immediate first deploy messaging, and service build/runtime/storage editing from the start
- update project editing and detail views to surface service types directly, explain the new routing model, and keep multi-service configuration aligned with the new create flow
- allow multiple public web services per project, route the primary web service through the project subdomain and custom domains, and assign additional web services their own service subdomains
- redesign the project service editor into overview, runtime, and storage tabs with denser service summaries, responsive layouts, and clearer grouping for multi-service configuration
- replace the project detail page's flat service list with a tabbed service browser that surfaces per-service network, runtime, and storage details along with mount backup and restore actions
- record the next service-platform implementation task list in `agent.txt` so work can continue cleanly across session compaction
- add per-service env vars plus docker build settings (`build_context`, `dockerfile_path`, `build_target`, and `build_args`) to the shared project model, sqlite persistence, deployment worker image builder, api schema, and generated frontend client
- queue the initial deployment immediately when a project is created, so new projects start cloning and building without a separate manual deploy action
- replay interrupted pending/cloning/building/pushing/starting deployments from persisted deployment rows on startup instead of failing them, and reuse the saved source metadata to requeue the worker job
- allow projects to run with zero public http services by removing the frontend's forced public-service fallback and by removing stale proxy routes when no service opts into public routing
- rebuild the service editor around overview/build/runtime/storage tabs with shared key/value editors for project env vars, service env vars, and build args, and expose private-vs-public routing clearly in the project ui
- move custom domain ownership from projects onto individual web services across the shared model, sqlite persistence, api validation, certificate issuance, proxy route refresh, and solidjs create/edit/detail views
- keep `/projects` as the compatibility route and api surface, but shift the visible dashboard copy to "groups" so it is clear that the parent object organizes services rather than owning their domains

0.1.10-alpha - 2026-03-08
- start managed database containers during database creation and persist failed provisioning attempts as failed database resources
- redesign the database detail page into overview/connect/access/recovery/backups/container tabs with a denser service summary and quick-connect panel
- mask database passwords and connection strings by default until explicitly shown, while keeping dedicated copy actions for each secret and endpoint
- navigate to the new database detail page after a successful create and refresh the databases list when provisioning fails
- add a bundled svg favicon for the dashboard frontend
- sync the frontend pnpm lockfile with the checked-in package dependencies so release builds succeed with frozen lockfiles
- add `mise`-driven `deploy-prod` and `release-prod` tasks that build from a
  clean worktree commit, upload the release binary, restart prod, and verify
  the dashboard endpoints
- bootstrap the oldest existing user to admin on startup if no admin exists,
  make the first new account admin, and restrict global settings plus system
  stats to admin users
- scope local database backups under per-database directories keyed by database
  id instead of a shared name-prefixed folder, so same-name databases cannot
  collide
- start managed queues during queue creation and persist failed queue startup
  attempts as failed resources instead of leaving pending metadata behind
- mark interrupted in-progress deployments as failed during startup recovery so
  restarts do not leave stale pending/building/starting rows behind
- hide the dashboard system monitor for non-admin users once host stats require
  admin access
- enable the workspace `uuid` v5 feature in the committed manifest so the clean
  release build matches the checked-in code and `mise run release-prod` does
  not depend on unstaged local manifest changes
- replace the container terminal websocket's query-string bearer token with a
  short-lived dedicated exec token issued over an authenticated post request
- add project-oriented routes and navigation on top of the existing
  multi-service app model, including `/projects` urls and project list cards
  that surface service counts
- promote the shared app model to a first-class `project` type, add dedicated
  `/api/projects` handlers and openapi operations, and switch the solidjs
  project pages to the project api while keeping legacy app compatibility
- remove the dead duplicate frontend embed/build path from `containr-proxy` so
  the dashboard bundle is only built into and served by `containr-api`
- add a dedicated managed database restart endpoint and expose a restart button
  on the database detail page header for running databases
- fix pgdog proxy startup by restoring the explicit pgdog binary entrypoint
  when passing `--config` and `--users` arguments to the container
- accept stored docker container ids during container ownership checks so
  terminal and other container endpoints work for managed databases and queues
- add a shared project env-var editor, expose shared env vars on project
  creation, and upgrade project editing to manage full multi-service
  definitions instead of only the primary service's port and replica count

0.1.9-alpha - 2026-03-07
- fix the app detail container monitor for multi-replica apps by refreshing the container list while deployments are live and labeling replicas distinctly in the api as `service #n`
- remove the legacy single-container deployment branch by normalizing apps into a default `web` service, routing legacy running deployments through the new service model until redeploy, and rejecting empty explicit service lists
- add explicit per-service public http selection for multi-service apps, persist it in sqlite, expose it in the api/ui, and fall back to `web` or the first service so older apps still route correctly
- make the dashboard's single-app instance count actually work by converting legacy single-container apps into a replicated `web` service when more than one instance is requested
- add service-level persistent app mounts with sqlite persistence, docker bind mounts, mount validation, and ui/api support for multi-service apps
- add per-service private registry credentials with encrypted persistence, authenticated image pulls during deployment, and ui/api support for image-based services
- add browser terminal access for running containers with a docker exec websocket bridge and an xterm-based frontend tab in the container monitor
- add per-service command, entrypoint, and working-directory overrides with sqlite persistence, deployment-time docker wiring, api validation, and advanced ui inputs for multi-service apps
- add explicit per-service additional container ports with sqlite persistence, docker exposed-port wiring, api validation, and ui support
- add service-mount backup and restore flows with tar archive endpoints, archive path validation, and app detail controls that work even when a service container is stopped
- rename the project from znskr to containr across crate names, binary/config names, example files, docs, ui copy, and internal docker naming
- split rustfs storage configuration into management, internal docker, and optional public proxy endpoints with bucket connection details exposed through the api and ui
- allow `containr.toml` deployments to override encryption through `CONTAINR_ENCRYPTION_KEY` while still accepting the legacy `ZNSKR_ENCRYPTION_KEY` during rollout
- route the base dashboard hostname through the api upstream for both ui and `/api` traffic so the renamed proxy deployment serves the dashboard correctly
- connect app containers to the shared `containr-internal` docker network before start so short-lived or restarting processes do not fail deployment during post-start network attachment
- replace bun-based frontend tooling with mise-managed node 24.14.0 and pnpm 10.30.3 across the repo build scripts and docs
- remove the local git push management and smart-http git endpoints from the api, proxy, ui, docs, and generated client schema
- add a database backend trait with config-selectable sled and sqlite implementations behind the shared database api
- enable sqlite metadata storage in wal mode with schema-managed tables and ordered deployment log persistence
- redesign the sqlite backend into typed relational tables for apps, env vars, domains, services, deployments, managed services, and github app installations instead of json blob rows
- hydrate nested app, service deployment, and github app installation relations from sqlite while keeping the public database api unchanged
- reject legacy sqlite `key/value(json)` tables at startup instead of auto-migrating them into the relational schema
- switch runtime database startup and examples to read the backend selection from the toml config
- fix github app and github oauth token decryption in deployment source resolution so stored secrets use the shared derived-key helper instead of raw config bytes
- preload saved deployment logs before opening the live build stream, and resume websocket log streaming from a supplied offset
- stop creating orphan pending deployments when source resolution or deployment queueing fails, and surface deploy trigger errors in the app detail ui
- fix github webhook deployments so failed source resolution or failed queue sends also clean up the pending deployment row
- stop swallowing github app config database read failures during deployment source resolution, so broken metadata reads fail fast instead of falling back silently
- paginate github app installation and repository listings so the repo picker and deploy token lookup see all accessible repos
- add periodic in-binary acme renewal passes for the dashboard domain and all managed custom domains
- persist stored certificates back to disk on startup and refresh pingora's tls cache when cert files change
- record certificate expiry from the issued leaf certificate instead of assuming a fixed 90 day lifetime
- fix managed service networking so apps, databases, and queues share a stable internal docker network
- add docker network aliases for app services and normalize managed service internal hostnames
- remove fixed host port binding for managed queues to avoid port collisions across instances
- pull missing managed database and queue images automatically before first container start
- add configurable public exposure for managed queues and optional custom external ports for both queues and databases
- let database and queue exposure settings persist without forcing stopped services to start
- add optional rustfs-backed database backup uploads that verify the uploaded object before reporting success
- switch storage buckets to server-managed rustfs credentials instead of misleading per-bucket client credentials
- add postgres-only point in time recovery for managed databases with wal archiving, local base backups, restore points, and recovery to a target time or restore point
- add optional pgdog frontends for managed postgres databases with api and ui controls for internal and public exposure
- persist managed database pitr/proxy metadata in sqlite and expose the new fields through the generated openapi client
- unify deployment job source resolution across github app, github oauth fallback, manual deploys, webhooks, and git push
- fix local-path deployment sources so validation and git-backed local repos clone without shallow-fetch errors
- fix manual deployments for filesystem-backed repositories so they resolve as local sources instead of remote git
- wait for managed queue and database health checks before reporting them as running
- make git post-receive hooks fail when deployment triggering fails instead of silently succeeding
- update dashboard copy from github-only wording to generic repository/source wording
- expose queue passwords in queue api responses and sync checked-in openapi artifacts
- add rustfs access/secret config fields, refresh the storage ui for server-managed buckets, and expose the new backup/exposure options in the ui

0.1.8-alpha - 2026-01-20
- add github app integration (coolify-style) with app manifest flow
- support jwt authentication and installation tokens for github api
- settings page: create/delete github app, manage installations
- newapp page: repo picker fetches from github app installations
- encrypted storage of app credentials (private key, secrets)

0.1.7-alpha - 2026-01-20
- enhance appdetail settings modal with caprover-style ui
- add environment variables bulk edit toggle for key=value format
- add instance count (replicas) configuration in app config section
- add deploy via image name section for direct docker image deployment
- add enable https button in http settings section
- reorganize modal into scrollable sections: http settings, source, env vars, app config

0.1.6-alpha - 2026-01-17
- add deployment logs modal to appdetail page
- add logs button to each deployment row with historical and live streaming
- add reissue certificate button to settings page
- create bucketdetail page with connection info and copy buttons
- add /storage/:id route for bucket details
- make bucket names clickable links in storage list
- improve queuedetail page with credentials section and copy buttons

0.1.5-alpha - 2026-01-17
- migrate to bollard 0.20 api for docker operations
- replace sync docker cli calls with async bollard client
- update all container/network/image operations to use bollard::query_parameters
- fix option types and generics for bollard 0.20 compatibility

0.1.4-alpha - 2026-01-17
- persist acme account credentials to avoid let's encrypt rate-limiting
- account credentials saved as account.json and reused across restarts

0.1.3-alpha - 2026-01-16
- auto-generate ssl certificates when app is created/updated with a domain
- add cert_request_tx channel to api state for proactive certificate issuance

0.1.2-alpha - 2026-01-16
- fix missing content-length headers in pingora proxy responses
- browsers now correctly load static files, acme challenges, and error pages

0.1.1-alpha - 2026-01-15
- trigger acme issuance when tls certs are missing
- add acme request worker with in-flight dedupe
- avoid upstream resolution panics in proxy
- route base domain api requests to the api server

0.1.0-alpha - 2026-01-15
------------------------

initial alpha release

core features:
- docker container deployment from github repositories
- automatic containerfile/dockerfile detection and building
- pingora reverse proxy with http/https routing
- acme/let's encrypt automatic ssl certificates
- sled embedded database for persistent state

protocol support:
- websocket passthrough for real-time applications
- grpc (http/2) passthrough support
- server-sent events (sse) streaming support

multi-container apps:
- container services with replica scaling
- service dependencies (depends_on)
- health checks with configurable intervals
- restart policies (never, always, onfailure)
- memory and cpu limits per service

environment and secrets:
- environment variables per app
- secret masking (values hidden in api responses)
- encrypted storage for sensitive values

managed services:
- managed databases (postgres, mysql, redis)
- managed queues (redis, rabbitmq)
- storage buckets

dashboard:
- solidjs dashboard with dark theme
- real-time container logs via websocket
- deployment history and status
- certificate management ui

authentication:
- jwt-based authentication
- github oauth integration
- user registration and login

api:
- restful api for all operations
- openapi documentation at /api/docs
- webhook support for github push events

documentation:
- docs/quickstart.txt: 5-minute quickstart guide
- docs/architecture.txt: system architecture overview
- docs/api-reference.txt: complete api documentation
- docs/configuration.txt: detailed config options
- docs/deployment-guide.txt: production deployment guide
- docs/troubleshooting.txt: common issues and solutions

known limitations:
- linux x86_64 only
- requires root for ports 80/443 (or use custom ports)
- acme staging mode recommended for testing
