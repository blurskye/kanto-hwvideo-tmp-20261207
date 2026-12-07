# API (kanto-api)

Authenticated ingress for the daemon: HTTP routes, the Iroh listener, and the
compatibility routes for OpenAI-, Anthropic- and Gemini-shaped requests. The
crate also re-exports the shared contracts.

Each module checks the caller and the request, then calls one domain service in
`kanto-runtime`. Put business rules in `kanto-runtime`, not here. See
[Architecture](../../docs/ARCHITECTURE.md).
