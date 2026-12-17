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

## A site of my Tailscale network does not open

It needs no rule. Turn Tailscale on with the account that has it: everything that
account allows works then. Only one account works at a time.

## A destination says "Tailscale"

Tailscale's routes come first. Either the active profile announces that network,
or an exit node carries everything. Another profile may not.

## A VPN says "unsupported"

It runs over PPP: L2TP, PPTP, SSTP or Fortinet SSL. NetworkManager never makes
its device ready for new routes, so Splitway cannot choose what goes through it
and leaves it as it is. Many servers offer OpenVPN as well: ask for a profile of
that kind.

An earlier version of Splitway could manage it, and broke it. The next one gives
it its original settings back when it starts. If `splitway doctor` still counts
it, NetworkManager refused: `splitway vpn set NAME --managed off` tries again.

## An OpenVPN server fails to "negotiate cipher"

The log of NetworkManager says `failed to negotiate cipher with server` right
after the password was accepted. Older servers, SoftEther among them, offer only
a cipher such as `AES-128-CBC`, which OpenVPN 2.6 no longer uses by default. Add
it to the profile:

```sh
nmcli connection modify NAME +vpn.data \
  "data-ciphers=AES-256-GCM:AES-128-GCM:CHACHA20-POLY1305:AES-128-CBC"
```

## The VPN asks for a password each time

GNOME keeps it, not Splitway. In GNOME Settings, Network, edit the VPN and store
the password for your user.

## Undo everything

```sh
systemctl --user stop splitway
splitway cleanup
```

Every VPN gets its original settings back. Reconnect it for them to take effect.
