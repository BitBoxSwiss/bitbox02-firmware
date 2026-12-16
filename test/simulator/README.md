# Simulator

## Screen log

The graphical simulator writes JSON Lines to stdout and diagnostics to
stderr. Pass `--quiet` to suppress screen events and keep warnings and
errors.

In the BitBox02 graphical simulator, `orientation_ready` indicates that the
sliders accept input. A `menu` event is followed by indexed `menu_item` events.
The `words` and `choices` fields of recovery screens are space-separated.

Use only test wallets. Screen logs include displayed passphrases and recovery
words. Debug firmware with RTT enabled logs the same fields as text.
Release firmware compiles out screen logging.

## Signals

The simulator can be forcefully shutdown with SIGTERM. It can also be told to
disconnect from the client using SIGHUP.

A wallet reset disconnects the graphical simulator from the client.
BitBox02 and Nova return to the lockscreen. BitBox03 returns to the welcome screen.
Reconnect to use the cleared wallet. The simulator applies `--preseed` only at startup.
