# Simulator

Build with `make simulator`, then run `test/simulator/target/release/simulator`.
It starts with the graphical device UI and no seed. Pass `--preseed` to load
the [test recovery phrase](../../BUILD.md#debugging-using-the-simulator) at startup
in either mode. The host protocol uses `--port` (default 15423).
All products support `--nogui` for headless operation. It requires
`--input-port`, which is optional in graphical mode.

Graphical and headless modes both run at 60 Hz by default, with the same
animations, delays, screensaver and gesture timing. Use the default mode
for timing tests.

Both modes run before the first TCP connection and between clients. The
simulator handles one host and one input client concurrently. Both connections
can be idle or reconnect independently.

With `--input-port 15424`, connect to TCP `127.0.0.1:15424` with a test driver
or `nc 127.0.0.1 15424`. Send one JSON object per line, including a final newline.
The simulator processes at most one line per frame. Input is one-way. Follow
the screen log on stdout to decide what to send next. Malformed lines produce
warnings on stderr. Lines longer than 1024 bytes including the newline close
the input connection.

## Slider input

BitBox02 and Nova wait for slider input on each interactive screen.

```sh
test/simulator/target/release/simulator --nogui --input-port 15424
```

Both modes wait for an orientation tap. When stdout shows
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

At 60 Hz the arrows meet after about 1.5 seconds. A pinch holds subsequent
input for the full `duration_ms`. With `--tickless`, a pinch completes
immediately regardless of `duration_ms`.

## Touchscreen input

BitBox03 accepts touchscreen events in both modes. Headless mode runs the
same LVGL interface in memory without a window or display server.

```sh
make simulator PRODUCT=bitbox03 DEBUG=no
test/simulator/target/release/simulator --nogui --input-port 15424
```

When stdout shows `{"level":"INFO","screen":"welcome"}`, connect the host
client. BitBox03 starts without an orientation prompt.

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

## Tickless mode

For faster headless tests, add `--tickless` to `--nogui`. This removes the
60 Hz frame limit and skips status delays. Screen events and required
gestures stay the same. On BitBox03, the LVGL clock advances by one
simulated frame per iteration so queued touches can run back to back.
On BitBox02 and Nova, tickless mode also disables the screensaver and
skips the orientation and unlock animations and the startup logo.

When idle, the simulator waits for socket activity for up to 20 ms so
firmware tasks and protocol timeouts still progress.

## Screen log

Debug and release builds write JSON Lines to stdout in both graphical and headless modes.
Each line contains one `INFO` event with a `screen` name and fields for that screen.
For example, a transaction review can end with these events.

```jsonl
{"level":"INFO","screen":"recipient","recipient":"Test Merchant","amount":"1 ETH"}
{"level":"INFO","screen":"total_fee","total":"1.000126 ETH","fee":"0.000126 ETH","longtouch":true}
{"level":"INFO","screen":"status","body":"Transaction\nconfirmed","success":true}
```

Capture the stream directly from the executable for CI.

```sh
make simulator DEBUG=no
test/simulator/target/release/simulator --nogui --tickless --input-port 15424 > screens.jsonl
```

Use only test wallets when screen logging is enabled. Both the simulator and ARM
debug firmware log confirmation text without redaction, including passphrases
and recovery words. A `menu` event is followed by its indexed `menu_item` events.
`show_mnemonic.words` and `quiz_mnemonic_word.choices` contain space-separated words.

Diagnostics go to stderr. `RUST_LOG` controls diagnostics independently of the
screen log. Pass `--quiet` to suppress the screen log and show only warnings and errors.
Debug ARM firmware sends the same screen fields as text over RTT. Release firmware
omits screen logging.

## Signals

SIGINT and SIGTERM stop the simulator. SIGHUP disconnects the current client;
the process and wallet state survive, and another client can connect. SIGHUP
without a client has no effect.

In both modes, a wallet reset simulates a reboot by closing the client connection.
BitBox02 and Nova return to the lockscreen. BitBox03 returns to the welcome screen.
The simulator stays running and accepts a new connection with an unseeded wallet,
even if it started with `--preseed`.

The BitBox02 Multi Linux release executable includes both modes. Its filename
comes from `--version` and follows
`bitbox02-multi-<firmware-version>-simulator<simulator-version>-linux-amd64`.
The simulator version is the package version in [Cargo.toml](Cargo.toml).
