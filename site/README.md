# containr website

Public website for containr, built with Solid.js, Vite and Tailwind CSS v4. It is a static multi-page site: `index.html`, `docs/` and `changelog/` are separate entry points that share the same bundle.

## Develop

```sh
pnpm install
pnpm dev
```

The dev server runs at `http://127.0.0.1:4174`. Docs pages import `../docs/*.md` and the changelog imports `../CHANGELOG.md` at build time. The one-click app showcase is extracted from `../web/src/lib/catalog/apps/` by the Vite plugin in `scripts/catalog-plugin.mjs`.

## Check and build

```sh
pnpm typecheck
pnpm lint
pnpm build
```

The production output is written to `dist/`.

## Deploy

Copy `dist/` to any static file host and serve it from the domain root. The paths `/docs/` and `/changelog/` are real directories with their own `index.html`, so no SPA rewrite rule is needed. Because asset URLs are root-relative, hosting the site under a subpath requires changing Vite's `base` option and testing the output again.

The site can also be served by containr as a static service, for example with the catalog's nginx static site template.
