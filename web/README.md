# Kinovna – web

The web UI of Kinovna: SvelteKit + Svelte 5 (runes), Tailwind, static build embedded in the server
binary (the server serves `web/build`). Shared code comes from `web-packages`
(`@kinovna/api-client` generated from `openapi/openapi.json`, `@kinovna/core`, `@kinovna/ui`,
`@kinovna/player`). The desktop app (`clients/desktop`) uses the same UI (`build:desktop`).

## Development

```sh
cd clients
pnpm install
pnpm --filter web dev            # Vite dev server (API proxied to the server)
pnpm -C web build                # build/ – embedded in the server binary
pnpm -C web exec svelte-check    # type check
```

After a UI change rebuild the web (`pnpm -C web build`) and the server (or `scripts\deploy.bat`),
because the server binary embeds the build.

## Layout

- `src/routes/(app)` – pages (home, library, item detail, lists, profile, `admin/*`)
- `src/lib/components` – components (dialogs, cards, search, player, admin panels)
- `src/lib` – session, live events (SSE), metadata sources, helpers
- texts: `web-packages/core/src/locales` (cs, sk, en)
- icons: `@lucide/svelte`
