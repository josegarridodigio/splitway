# Troubleshooting

Start with these two. Neither changes anything:

```sh
splitway doctor                      # is everything in place?
splitway check build.example.com     # where does it go, and why?
```

The daemon's log is in `journalctl --user -u splitway`.

## The icon is not in the top bar

GNOME on Wayland looks for new extensions only at login: log out and in. If it
is still missing, `gnome-extensions enable splitway@josegarridodigio.github.io`.

## "Splitway is not running"

`systemctl --user start splitway`, or *Start it* in the menu. If it stops again,
the log says why. Exit status 78 means that `~/.config/splitway/config.toml` is
not valid. Splitway never overwrites it: fix it or move it away.

## Everything goes through the VPN, and it is slow

The VPN was turned on from GNOME's menu, which means all traffic. Choose *Only
the chosen destinations* under the VPN's switch.

## An internal site stopped working

It probably worked because the VPN carried everything. Add it. Sites often need
others, such as a login page: `*.example.com` covers every subdomain, but not
`example.com` itself.

If it needs an internal name that is not listed, it does not resolve either. Add
that name too.

## A destination says "Waiting"

No program has asked for that name yet, or it has no address. Open the site, or
run `splitway check` with the name.

## A wildcard does not catch a site

The browser may use its own encrypted DNS. Turn that off, or add the exact
domain.

## A destination of Tailscale does not open

Its line in the menu says why:

- *Off*: opening it turns Tailscale on, unless you turned it off less than 5
  minutes ago or disabled that in the preferences. Programs that use the address
  instead of the name do not turn it on.
- *In use: …*: another account is active, and Tailscale uses one at a time.
  Change it in the menu.
- *This account does not reach …*: no device of that account has the address.
  Two profiles can have the same name and be different networks. Once each has
  been used, the menu shows the network next to the name.

## A destination says "Tailscale"

Tailscale's routes come first. Either the active profile announces that network,
or an exit node carries everything. Another profile may not.

## The VPN asks for a password each time

GNOME keeps it, not Splitway. In GNOME Settings, Network, edit the VPN and store
the password for your user.

## Undo everything

```sh
systemctl --user stop splitway
splitway cleanup
```

Every VPN gets its original settings back. Reconnect it for them to take effect.
