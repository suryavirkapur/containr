# containr website

Public website for containr, built with Solid.js, Vite and Tailwind CSS v4. It is a static multi-page site (`index.html`, `docs/` and `changelog/`) served as Cloudflare Workers static assets, with a small Worker for dynamic release endpoints.

## Develop

```sh
pnpm install
pnpm dev
```

The Vite dev server runs at `http://127.0.0.1:4174`. Docs pages import `../docs/*.md` and the changelog imports `../CHANGELOG.md` at build time. The one-click app showcase is extracted from `../web/src/lib/catalog/apps/` by the Vite plugin in `scripts/catalog-plugin.mjs`.

## Worker

`wrangler.jsonc` configures the Worker for `containr.svk77.com` in the Cloudflare account already committed there. `pnpm build` runs Vite and then copies `../install.sh` into `dist/install.sh`; the script is not duplicated in git. The Worker:

- serves `/install.sh` as `text/x-shellscript` from those static assets;
- serves `/api/releases` and `/api/releases/latest?channel=stable|prerelease` as a normalized feed built from GitHub releases;
- refreshes that feed from GitHub every 10 minutes with a cron trigger and stores it in the `RELEASES` KV namespace, so requests never wait on GitHub or hit its rate limit. An optional `GITHUB_TOKEN` secret (`wrangler secret put GITHUB_TOKEN`) authenticates the refresh.

Useful commands:

```sh
pnpm typecheck
pnpm lint
pnpm test
pnpm build
pnpm dev:worker
```

`pnpm dev:worker` rebuilds and starts `wrangler dev`. Locally the release API uses a local KV namespace and calls the real GitHub API on the first request.

## Deploy

Deployments are manual for now:

```sh
pnpm deploy
```

This builds the site and runs `wrangler deploy`. You need a Cloudflare API token or `wrangler login` session with permission to deploy the Worker in the configured account. The route is the custom domain `containr.svk77.com`; DNS for that hostname must already point at Cloudflare in the `svk77.com` zone. Do not commit Cloudflare credentials.
