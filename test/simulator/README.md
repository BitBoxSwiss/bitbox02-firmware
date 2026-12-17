# Simulator

Build with `make simulator`, then run `test/simulator/target/release/simulator`.
It starts with the graphical device UI and no seed. Pass `--preseed` to load
the [test recovery phrase](../../BUILD.md#debugging-using-the-simulator) at startup
in either mode. The host protocol uses `--port` (default 15423).
All products support `--nogui` for headless operation. It requires
`--input-port`, which is optional in graphical mode.

## Client actions

For client tests, start with the unlocked test wallet and use `accept` and
`reject` to answer prompts on BitBox02, Nova and BitBox03.

```sh
make simulator DEBUG=no
test/simulator/target/release/simulator --nogui --tickless --preseed --unlock --input-port 15424
```

Omit `--preseed --unlock` to test wallet setup. Use only test wallets. Screen
logs can contain recovery words and passphrases in plain text.

Read JSON Lines from stdout. A screen with an `actions` array is waiting for
one of the listed responses. Send one JSON object followed by a newline to
`127.0.0.1:15424`. Use a separate connection for the host protocol on port
15423. To send responses by hand, run `nc 127.0.0.1 15424` in another terminal.

| Input | Effect |
| --- | --- |
| `{"event":"accept"}` | Choose the default orientation, approve a prompt or submit the current text. |
| `{"event":"reject"}` | Activate the prompt's cancel control. Only available when listed in `actions`. |

On BitBox02 and Nova, send `{"event":"accept"}` when you see
`{"level":"INFO","screen":"orientation_ready","actions":["accept"]}`.
Wait for `lockscreen` before connecting the host. On BitBox03, connect the
host at `welcome`. Accept the pairing prompt on the device and complete
pairing in the client.

### Test a cancellation

To cancel a BitBox02 transaction at the fee review, accept earlier prompts,
including the recipient. Wait for the `total_fee` event on stdout.

```json
{"level":"INFO","screen":"total_fee","total":"1.000126 ETH","fee":"0.000126 ETH","actions":["accept","reject"]}
```

Send this line on the input connection.

```json
{"event":"reject"}
```

Check that the client reports a user cancellation. The simulator performs
the device gesture, so the firmware handles the result and any follow-up
prompts. The same test can retry and send `{"event":"accept"}` to sign.
The simulator handles the required pinch or slide.

A test driver can make this decision for each screen. In this example,
`screens` is the simulator's stdout stream and `controls` is the connected
input socket. Run the loop alongside the host client so that it can respond
while the client waits for the device.

```python
import json

reject_next = "total_fee"
for line in screens:
    event = json.loads(line)
    actions = event.get("actions", [])
    if event["screen"] == reject_next and "reject" in actions:
        controls.sendall(b'{"event":"reject"}\n')
        reject_next = None
    elif "accept" in actions:
        controls.sendall(b'{"event":"accept"}\n')
```

Respond once per prompt. Unavailable actions produce a warning on stderr.
To select a menu item or type recovery words, send
[slider](#slider-input) or [touchscreen](#touchscreen-input) events.

## Screen log

Simulator v2 replaces the v1 text log with JSON Lines. Debug and release builds
write the log to stdout in both graphical and headless modes.
The log reports readiness, prompts and success or failure. Each line contains
`level` and `screen`. Prompts that support `accept` or `reject` list them in
`actions`. Confirmations keep the displayed `title` and `body` so
clients can check addresses. Use the transaction fields when available
and avoid relying on the exact wording of prompts.

For example, a BitBox02 transaction review can end with these events.

```jsonl
{"level":"INFO","screen":"recipient","recipient":"Test Merchant","amount":"1 ETH","self_transfer":false,"actions":["accept","reject"]}
{"level":"INFO","screen":"total_fee","total":"1.000126 ETH","fee":"0.000126 ETH","actions":["accept","reject"]}
{"level":"INFO","screen":"status","id":"transaction_confirmed","body":"Transaction\nconfirmed","success":true}
```

Transaction confirmations and statuses used by the Bitcoin vectors include a
language-independent `id`. Use the ID and its data fields for assertions. For example,
a `high_fee` confirmation includes `percent` and `basis`. Other prompts may omit `id`.

Recipient events use a boolean `self_transfer` and keep the address separate from
the translated ownership label. When the device identifies a specific account,
`account` contains its one-based number or registered name. Swap prompts include
the displayed `title` and both amounts in `from` and `to`.

Capture the stream directly from the executable for CI.

```sh
make simulator DEBUG=no
test/simulator/target/release/simulator --nogui --tickless --input-port 15424 > screens.jsonl
```

Diagnostics go to stderr. `RUST_LOG` controls diagnostics independently of the
screen log. Pass `--quiet` to suppress the screen log and show only warnings and errors.
Debug ARM firmware logs screens as text over RTT. The `actions` field is
simulator-only. Release firmware omits screen logging.

A `menu` event is followed by `menu_item` events with the displayed `text`.
The fields `show_mnemonic.words` and `quiz_mnemonic_word.choices` contain
space-separated words. The simulator and ARM debug firmware log this content
in plain text. Use only test wallets.

## Timing and connections

Graphical and headless modes both run at 60 Hz by default, with the same
animations, delays, screensaver and gesture timing. Use the default mode
for timing tests.

Both modes run before the first TCP connection and between clients. The
simulator handles one host and one input client concurrently. Both connections
can be idle or reconnect independently.

The simulator processes at most one line per frame. Input is one-way. Follow
the screen log on stdout to decide what to send next. Malformed lines produce
warnings on stderr. Lines longer than 1024 bytes including the newline close
the input connection.

## Slider input

For BitBox02 and Nova UI regression tests, the raw equivalent of accepting
`orientation_ready` is a bottom slider tap.

```json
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

## Signals

SIGINT and SIGTERM stop the simulator. SIGHUP disconnects the current client;
the process and wallet state survive, and another client can connect. SIGHUP
without a client has no effect.

In both modes, a wallet reset simulates a reboot by closing the client connection.
BitBox02 and Nova return to the lockscreen. BitBox03 returns to the welcome screen.
The simulator stays running and accepts a new connection with an unseeded wallet,
even if it started with `--preseed`.

## Compatibility tests

Run the BitBox02 suite from the repository root with the Python dependencies installed.

```sh
make simulator PRODUCT=bitbox02 DEBUG=no
PYTHONPATH=py/bitbox02 python test/simulator/test_simulator.py --jobs 4
make simulator PRODUCT=bitbox02 DEBUG=yes
PYTHONPATH=py/bitbox02 python test/simulator/test_simulator.py --debug --jobs 4
cargo test --manifest-path test/simulator/Cargo.toml -- --test-threads 1
```

CI runs up to four tests at a time, each with its own simulator process and
TCP ports. The suite uses `--tickless` except when testing normal startup
timing. Omit `--jobs` to run serially or select individual tests with unittest
arguments.

The integration tests remove display-server environment variables. The
[test driver](driver.py) uses client actions and sends slider events for
mnemonic workflows, including the [keyboard taps](word-taps.txt) for the test
wallet. The tests exercise real Noise sessions, wallet recovery, signing,
payment-request identities, reset, signals, TCP framing and reconnection.

`--binary PATH` tests a packaged or
alternate executable. The tests use the release simulator by default and the debug
simulator with `--debug`. The terminal and redirected stdout tests check the
recipient, amount, total and fee during signing. `--legacy` skips scenarios
the C executable does not support.

The BitBox02 Multi Linux release executable includes both modes. Its filename
comes from `--version` and follows
`bitbox02-multi-<firmware-version>-simulator<simulator-version>-linux-amd64`.
The simulator version is the package version in [Cargo.toml](Cargo.toml).

The BitBox03 tests exercise high-level actions and raw touchscreen input.
They cover PIN setup, cancellation and retry, passphrase settings and
reconnection after a wallet reset.

```sh
make simulator PRODUCT=bitbox03 DEBUG=no
PYTHONPATH=py/bitbox02 python test/simulator/test_simulator.py BitBox03Tests
```
