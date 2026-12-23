# LisekMovie-plugin-imvdb

IMVDb metadata provider extension for [LisekMovie](https://github.com/LisekMovieApp/LisekMovie-app), the self-hosted video-on-demand server.

| | |
|---|---|
| Provider key | `imvdb` |
| Covers | Music videos (in movie libraries) |
| Status | Basic |
| API key | Required (`IMVDB-APP-KEY`). IMVDb no longer registers new applications, so only an existing key works |
| Fix match ids | `imvdb:121779770452`, or the number with IMVDb picked |

## What it does

Video search and lookup with artists, year, directors and stills. Titles read `Artist - Song`; automatic matching only takes a video whose title equals the file name (year within one), so a feature film never becomes a music video.

Extra data for later (`item_external_metadata`): `staff`, `videos`, `facts`, in the same request (`include=`).

What every plugin can and cannot do: [docs/WTYCZKI_STAN.md](docs/WTYCZKI_STAN.md) (Polish).

## Terms of the source

1,000 requests a minute; the data may not be used to build another music video database ([API](https://imvdb.com/developers/api)).

## How it plugs in

The crate implements `lisek_plugin_api::MetadataProvider` and is compiled into `lisek-server` as a Cargo path dependency; there is no runtime plugin loading. Clone it **next to** `LisekMovie-app`:

```
LisekMovie/
  LisekMovie-app/
  LisekMovie-plugin-imvdb/
  ...
```

The server lists the provider under **Admin → Plugins**. Turn it on, add the key if it needs one, test the connection, and set its priority, globally or per library. A plugin that is off makes no requests.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check licenses sources bans
```

Tests run against a local mock server; nothing calls the real service.

## License

[MIT](LICENSE), like LisekMovie itself.
