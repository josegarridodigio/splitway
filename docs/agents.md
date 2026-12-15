# Splitway for agents

An agent can do everything the menu does, with the same checks. Nothing here
exposes VPN credentials, opens a port or needs a password.

## Claude Code

```
/plugin marketplace add josegarridodigio/splitway
/plugin install splitway@splitway
```

The plugin registers the MCP server and adds a skill. `splitway` has to be in
`PATH`.

## Other MCP clients

Run `splitway mcp` as a stdio server:

```json
{ "mcpServers": { "splitway": { "command": "splitway", "args": ["mcp"] } } }
```

Tools that only read are annotated as such, so a client can allow them without
asking: `status`, `check`, `history`, `doctor` and `config_export`.

## Without MCP

Every command takes `--json` and prints one object. `splitway schema` prints the
JSON Schemas. Nothing ever prompts.

| Exit status | Meaning |
|---|---|
| 0 | Done, or already as asked (`"changed": false`) |
| 1 | It failed |
| 2 | Wrong usage |
| 3 | The daemon is not running |
| 4 | Refused by a check, such as an invalid target |
| 5 | The user has to confirm it: repeat with `--yes` |

Errors have a stable `code`, a `message` and a `hint` with the next step:

```json
{"api":1,"error":{"code":"needs-confirmation","message":"…","hint":"…"}}
```

`--dry-run` works with every change. To edit many things at once, export,
edit, rehearse and apply:

```sh
splitway config export > splitway.json
splitway --json --dry-run config apply splitway.json
splitway config apply splitway.json
```

## What the user sees

Changes appear in the menu at once. `splitway history` and the preferences show
the last 50, and whether they came from the menu, the command line or MCP.

This is a record, not a barrier: any program of the user can call the daemon.
Confirmation protects from mistakes, not from a hostile program.
