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

## Graphical input

With `--input-port 15424`, connect to TCP `127.0.0.1:15424` with a test driver
or `nc 127.0.0.1 15424`. Send one JSON object per line, including a final newline.
The simulator processes at most one line per frame. Input is one-way. Follow
the screen log on stdout to decide what to send next. Malformed lines produce
warnings on stderr. Lines longer than 1024 bytes including the newline close
the input connection.

## Slider input

Run the BitBox02 or Nova graphical simulator with `--input-port 15424`.
When stdout shows
`{"level":"INFO","screen":"orientation_ready"}`, tap the
bottom slider once to keep the default orientation. Wait for the `lockscreen`
event before starting the host workflow.

```jsonl
{"event":"tap","slider":"bottom","position":128}
```

Positions run from 0 (left) to 255 (right) on the physical `top` and `bottom`
sliders. In the default orientation, these examples tap the checkmark, tap the
cross, slide left, and hold both sliders at their right ends for two seconds.

```jsonl
{"event":"tap","slider":"top","position":240}
{"event":"tap","slider":"top","position":10}
{"event":"slide","slider":"bottom","from":220,"to":30}
{"event":"pinch","duration_ms":2000}
```

A pinch holds subsequent input until it ends. By default, `duration_ms` is
wall time. Short holds can fail to confirm.

## Touchscreen input

BitBox03 accepts touchscreen events in graphical mode.

```sh
make simulator-graphical PRODUCT=bitbox03 DEBUG=no
test/simulator-graphical/target/release/simulator-graphical --input-port 15424
```

Coordinates are pixels on the device screen, independent of the window size.
The origin is the top left. `x` increases to the right (0–479) and `y` increases
downwards (0–799). A `tap` presses and releases at the same point. For example,
to tap the checkmark when the pairing code appears, send

```jsonl
{"event":"tap","x":360,"y":720}
```

To hold, send a `touch` with `pressed: true`. Send more pressed samples to drag,
then release with `pressed: false`. Disconnecting also releases the touch.
For example, to slide the confirmation control to the right, send

```jsonl
{"event":"touch","x":60,"y":725,"pressed":true}
{"event":"touch","x":120,"y":725,"pressed":true}
{"event":"touch","x":180,"y":725,"pressed":true}
{"event":"touch","x":240,"y":725,"pressed":true}
{"event":"touch","x":300,"y":725,"pressed":true}
{"event":"touch","x":360,"y":725,"pressed":true}
{"event":"touch","x":420,"y":725,"pressed":true}
{"event":"touch","x":435,"y":725,"pressed":true}
{"event":"touch","x":435,"y":725,"pressed":false}
```

## Signals

The simulator can be forcefully shutdown with SIGTERM. It can also be told to
disconnect from the client using SIGHUP.

A wallet reset disconnects the graphical simulator from the client.
BitBox02 and Nova return to the lockscreen. BitBox03 returns to the welcome screen.
Reconnect to use the cleared wallet. The simulator applies `--preseed` only at startup.
