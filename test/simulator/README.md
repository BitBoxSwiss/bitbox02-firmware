# Simulator

## Screen log

The C and graphical simulators write one JSON object per screen event to stdout.
Diagnostics go to stderr. Pass `--quiet` to suppress screen events and keep
warnings and errors.

Build the C simulator and capture the screens shown during a client session.

```sh
make simulator
./build-build-noasan/bin/simulator > screens.jsonl
```

In another terminal, run `./py/send_message.py --simulator` and set a device name.
The confirmation and result look like this.

```jsonl
{"level":"INFO","screen":"confirm","title":"Name","body":"Test wallet","longtouch":false,"scrollable":true,"accept_only":false,"accept_is_nextarrow":false,"display_size":0}
{"level":"INFO","screen":"status","title":"Success","success":true}
```

The C simulator automatically accepts prompts. During recovery it enters the
test phrase using the slider taps in [word-taps.txt](word-taps.txt) and selects
the last word from the menu. It answers the quiz using the words shown on
screen, even with `--quiet`.

In the BitBox02 graphical simulator, `orientation_ready` indicates that the
sliders accept input. A `menu` event is followed by indexed `menu_item` events.
The `words` and `choices` fields of recovery screens are space-separated.

Use only test wallets. Screen logs include displayed passphrases and recovery
words. Debug firmware with RTT enabled logs the same fields as text.
Release firmware compiles out screen logging.

After building the C simulator, run the screen log tests from the repository root.

```sh
PYTHONPATH=py/bitbox02 python test/simulator/test_screen_log.py
```

## Signals

The simulator can be forcefully shutdown with SIGTERM. It can also be told to
disconnect from the client using SIGHUP.
