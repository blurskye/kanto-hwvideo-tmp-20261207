# Security policy

Report vulnerabilities privately through the Forgejo repository's security
contact or private issue channel. Do not include tokens, cookies, profiles,
network bodies, screenshots, heap snapshots, or other captured user data in a
public issue.

Security reports should include the AgentFox commit, Firefox version, operating
system, render mode, engine transport, minimal reproduction, and whether the
daemon or Firefox WebDriver BiDi listener was enabled outside the default pipe
mode. The maintained surface is the latest published AgentFox
branch and its pinned Firefox patch baseline.

AgentFox treats profile ownership/mode checks, inherited-pipe framing,
loopback-only WebSocket endpoint validation, command bounds, response-ID
validation, mandatory input/lifecycle cleanup, MCP header/body validation,
OAuth audience/scope/subject checks, per-subject session/profile/event ownership,
remote artifact path confinement, bounded event followers/retention, sensitive-value redaction, and mode-`0600`
artifacts as security boundaries. Changes that weaken one of these require an
explicit security review and a regression test.

OAuth MCP multi-user mode requires an introspection response with a stable,
nonempty `sub`, the configured resource/audience, and `agentfox:control`.
AgentFox does not trust a user ID supplied in tool arguments. Static bearer-token
HTTP and stdio are single trusted-tenant modes. Tenant ownership prevents API
cross-access; it is not an OS security boundary, network egress sandbox, or
hard process isolation. Event URLs, notification titles/bodies, and DOM status
URLs are authenticated user data and must be protected like other browser
artifacts. Firefox Web Push network connections stay disabled unless a new
session explicitly uses `--web-push` or `launch_options.web_push=true`. Hostile
mutually untrusted users still require separate
Unix users/containers and network policy.

## Protected browser networking

Proxy mode has no IP egress from Firefox's network namespace; Firefox can
make SOCKS CONNECT requests on a per-session Unix socket with peer UID and
browser-ancestry checks. The daemon resolves the upstream proxy itself, not
browsed hostnames. HTTP Basic and SOCKS username/password are plaintext to the
proxy unless the upstream uses HTTPS. For OAuth owners, the daemon rejects
non-public proxy DNS answers and pins a validated IP; TLS still verifies the
configured proxy hostname. Prefer piped stdin to putting a password in argv.
Neither environment variables nor stored account credentials are protected
from same-user process/file inspection. Account files are not encrypted.

VPN mode routes unmarked IP traffic only over the WireGuard or OpenVPN
interface. IPv4 slirp underlay routes require a mark unavailable to Firefox's
nested user namespace. Endpoint DNS bootstrap is host-side; use numeric
endpoints to avoid that lookup. WireGuard accepts one full-tunnel peer with
numeric DNS; OpenVPN accepts one client remote, embedded certificates or
local credential files, and static or pushed numeric DNS. Neither executes
hooks from the supplied profile. Make local key/password files mode `0600`.

Network and mount namespaces cover IP traffic and mask common filesystem
resolver and desktop service sockets. They are not a general filesystem
sandbox: arbitrary Unix sockets, the host display in `--headed`, the broker
itself, and compromised same-user software are not covered. Use `--virtual`
or native headless for isolation from the host display. `net check` is an
explicit request to an external HTTPS service by default (or a daemon-side
`AGENTFOX_NET_CHECK_URL` override); its report is not a leak audit.
