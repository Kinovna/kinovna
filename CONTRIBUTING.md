# Contributing to Kinovna

Thanks for your interest! Bug reports, ideas and pull requests are welcome.

## Before you start

- For anything bigger than a small fix, open an issue first so we can agree on the approach.
- Plugins are developed separately on top of the [Kinovna SDK](https://github.com/Kinovna/kinovna-sdk);
  a feature that fits a plugin should not go into the server.

## Development

See [README.md](README.md) for the build. In short:

```sh
pnpm install
pnpm build                       # web UI (served by the server from web/build)
cargo test --workspace           # tests need a MariaDB, see README
cargo clippy --workspace --all-targets -- -D warnings
pnpm -s check                    # svelte-check of the web UI
```

- After changing the API, regenerate the schema: `cargo run -q --bin kinovna -- openapi > openapi/openapi.json`
  and `pnpm gen:api`.
- Database changes go into a new file in `migrations/`; never edit an existing migration.
- The web UI uses Svelte 5 runes and [lucide](https://lucide.dev) icons; user-facing texts go
  into the locales (`web-packages/core/src/locales`, English, Czech and Slovak).
- Code, comments, docs and commit messages are in English.

## License

By contributing you agree that your contribution is licensed under the
[GNU AGPL-3.0](LICENSE), the license of this project.
