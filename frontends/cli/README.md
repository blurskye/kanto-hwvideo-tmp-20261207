# CLI and terminal UI (kanto-cli)

`kanto` is the command-line client. It runs prompts, manages chats, projects and
attachments, and opens a terminal UI built with Ratatui. It talks to the
installed daemon through `kanto-client` and keeps no chats of its own.

## Start

Install `kanto-daemon` and its `public/` bundle beside `kanto`, or set
`KANTO_DAEMON_EXE` to an absolute production daemon executable. `kanto` does not
search the PATH or the build output. Data lives in `KANTO_DATA_DIR`, else
`$XDG_DATA_HOME/kanto`, else `~/.local/share/kanto`. The web app is served at
http://localhost:8192.

```sh
kanto --headless                     # start or attach to the daemon, print its identity, exit
kanto                                # open the terminal UI, signed in as this computer's owner
kanto web                            # open the web app with a one-time sign-in link
kanto login USERNAME                 # password sign-in, from a real terminal
```

## Prompts and runs

```sh
kanto -p "explain this change"       # same as --run
kanto run --provider custom --model exact-model --thinking high explain this crate
kanto run --json summarize this project
kanto resume --chat 42               # follow a run and answer its questions
kanto sessions                       # chats saved on the backend
```

Options go before the prompt words. Human mode prints only the final answer on
stdout. Progress and errors go to stderr. A failed, interrupted or cancelled run
exits nonzero. Ctrl+C asks the backend to cancel the run. `--json` prints version 1
JSON lines: a `run_attached` record, then one `run_event` record per event.

If a run asks a question and there is no terminal, the command stops and prints
the question. Answer it in the terminal UI, or run `kanto resume --chat ID`.

`--codemode off|on|only` sets how tools are offered for one run. `only`, the CLI
default, leaves the `exec` script tool and questions as the direct tools, so
other tools are called from inside scripts.

## Access

```sh
kanto --access readonly --run "inspect this change"
kanto run --chat 42 --access full-access run the requested checks
```

- `readonly`: no edits and no commands.
- `workspace-write`: edits files and runs commands within the project's grants. New chats start here.
- `auto-review`: a reviewer checks commands that are not allowlisted.
- `full-access`: anything this machine allows. It is not a sandbox.

Without `--access`, an existing chat keeps its saved choice. `/plan` restricts
effects whatever the access level.

## Projects and attachments

```sh
kanto project                                   # authorized project directories
kanto project --register /absolute/runtime/directory
kanto project --select PROJECT_ID
kanto attachments --upload ./note.txt
kanto --attach ./note.txt --run "Summarize this attachment"
```

Files you select are uploaded, so they can sit outside the project. Attachments
are private to the enabled administrator and the registered project. Uploads and
reads move in 256 KiB chunks.

## Paired machines

On the other machine, open Settings > Access & devices > Pair a device and copy
its ticket. Run `kanto machines pair` and paste the ticket when prompted.
`kanto machines list` lists paired machines. `--machine ID` runs a command on
one of them, and `kanto --machine ID` opens the terminal UI there. A paired
machine has no default project, so select
one with `kanto --machine ID project --select PROJECT_ID`. If a machine is
unreachable or unauthorized, the command fails. It never falls back to this computer.

## Terminal UI

- Enter sends. Esc or Ctrl+C cancels a running run. Esc closes the top panel first.
- Ctrl+R reconnects. PageUp, PageDown and End scroll.
- `/help`, `/commands` and `/shortcuts` list the keys and commands.
- `/agents`, `/agent ID`, `/accounts PROVIDER`, `/models PROVIDER ACCOUNT_ID`,
  `/model PROVIDER/MODEL` and `/thinking LEVEL` inspect or pin a selection.
- `/resume CHAT_ID`, `/search QUERY`, `/new`, `/runtime`, `/memory QUERY` and `/clear`.
- `/goal TEXT` sets the chat's goal, and `/goal --clear` removes it.
  `/goal --forget` releases an unconfirmed new-goal lock in the TUI without
  clearing a saved goal. Check Chats before trying again.
- `/remote` switches between this computer and its paired machines. A switch is
  refused while the current chat has unsent edits or a run in progress.
- `/access`, `/attachments`, `/attach ID` and `/detach ID` manage access and attachments.
- `NO_COLOR` or `--no-color` turns off color.

## Accounts and configuration

```sh
kanto accounts custom                          # accounts for a provider
kanto accounts custom --refresh ACCOUNT_ID     # reload one account's model list
kanto models custom ACCOUNT_ID
kanto configuration > configuration.json       # save the machine's settings to a file
kanto configuration --save configuration.json  # send the edited file back
```

Accounts belong to the administrator who created or claimed them. Provider keys
are not accepted on the command line; enter them in a graphical app. A saved file
that is out of date conflicts instead of overwriting newer settings.

## Checks

Run these on the builder:

```bash
scripts/builder linux -- cargo test --locked --offline -p kanto-cli -p kanto-client -p kanto-contracts
scripts/builder linux -- bash scripts/check-client-boundary.sh terminal
```

The end-to-end check needs a VPS with a built package and Linux pidfd support.
Run it from `kanto/`. It uses a disposable port and private data directories:

```sh
python3 -B scripts/check-cli-daemon.py /absolute/kanto /absolute/package/kanto-daemon
```
