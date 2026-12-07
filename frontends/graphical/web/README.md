# Web (kanto-web)

The web app is Dioxus. The `server` build runs the daemon and serves the app
with server-rendered pages. Browsers never hold Iroh endpoints or stored secrets.

## Build

Builds run on the builder. From `kanto/`:

```bash
scripts/builder web -- dx build --package kanto-web --platform web --renderer web --frozen --fullstack true --codesign false
```

Add `--artifact DIR` before `--` to fetch the output.

## Run

Set `KANTO_PUBLIC_ORIGIN` to the exact origin the browser uses. HTTPS origins get
Secure session cookies. Only loopback origins may use plain HTTP. Never expose a
raw backend port around a TLS proxy. The first owner's setup token is in the data
directory's `initialization-token` file, not in the logs.

## Browser startup check

After building, from `kanto/`, with Chromium and Playwright installed:

```bash
python3 scripts/check-web-startup.py target/dx/kanto-web/debug/web/server \
  --browser /absolute/path/to/chromium \
  --playwright /absolute/path/to/node_modules/playwright
```

The check starts its own server and browser, with private HOME, XDG and data
directories on an ephemeral port. It creates a disposable owner and makes no
provider calls. Never point it at an existing user database.
