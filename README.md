# mifit-exporter

Export Mi Fit / Zepp Life scale readings to CSV or JSON from the command line using Xiaomi OAuth.

## Install

```sh
cargo install mifit-exporter
```

## Usage

Sign in with your Xiaomi account and save reusable session tokens (handles one-time 2FA if Xiaomi requests it):

```sh
MIFIT_EMAIL=you@example.com MIFIT_PASSWORD=secret \
  mifit-exporter --save-env ~/.config/mifit.env --out ./export
```

Subsequent runs reuse `MIFIT_TOKEN` and refresh silently via `MIFIT_XIAOMI_TOKEN`:

```sh
set -a; source ~/.config/mifit.env; set +a
mifit-exporter --save-env ~/.config/mifit.env --out ./export
```

Write daily averages to stdout:

```sh
mifit-exporter --daily > scale.csv
```

## License

MIT
