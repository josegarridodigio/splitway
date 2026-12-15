---
name: live-network-test
description: Use before testing Splitway against a real VPN or a real network, or before running anything that connects a VPN or changes routes or DNS. Says how to do it without leaving a machine, yourself included, without a connection.
---

# Testing on a real network

The simulated NetworkManager covers the logic. A real one finds what nobody thought of:
every serious bug of 0.1.1 came from here. It can also cut the connection of the machine.

## Before

1. **Ask the user**, unless they have already allowed this very test.
2. **Not on the machine you run on**, if the VPN may carry everything: it takes your own
   connection with it, and you cannot undo what you can no longer reach.
3. Write down how things are: connected VPNs, the default route, `never-default` of each
   profile, the configuration, whether the service runs. You have to leave them so.

## During

- **The undo comes first**, in a process that needs neither the network nor you:

  ```sh
  systemd-run --user --timer-property=AccuracySec=1s --on-active=60 \
      sh -c 'nmcli connection down VPN; systemctl --user stop splitway'
  ```

  Without `AccuracySec` it can come a minute late. If it cannot be scheduled, stop.
- Run the test as a unit of its own that writes to a file, and read the file afterwards.
  A test that depends on your SSH session ends when the network does.
- Over SSH, `nmcli` has no permissions. Use `systemd-run --user`, with
  `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` of the desktop's user.
- Repeat. One success proves little about a race: ten in a row of each sequence, with the
  old version failing the same test.
- systemd allows 5 starts in 10 s. More look like a failure of the service.

## Read the result twice

Look at everything that was printed, not only at what you were testing. "The site works"
hid a VPN that had been set to carry all traffic. When something does not fit, put
`splitway history` and `journalctl -u NetworkManager` (its `audit:` lines say who asked for
what) side by side before explaining it.

## After

Leave the machine as it was, check that the default route and the network answer, and
cancel the timers. Then add what was learned to `docs/validation.md` and to
`kb/splitway/`, without names or addresses.
