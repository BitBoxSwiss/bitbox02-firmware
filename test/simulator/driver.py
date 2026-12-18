# SPDX-License-Identifier: Apache-2.0

"""Input for simulator integration tests."""

import json
from pathlib import Path

# Left, middle and right taps on the wordlist keyboard, up to autocomplete.
WORD_TAPS = [
    line.split()[1] for line in Path(__file__).with_name("word-taps.txt").read_text().splitlines()
]


def tap(slider, position):
    return json.dumps({"event": "tap", "slider": slider, "position": position}).encode() + b"\n"


NEXT = tap("top", 240)
FORWARD = tap("bottom", 240)
SELECT = tap("bottom", 128)
REJECT = b'{"event":"reject"}\n'


class Driver:
    def __init__(self):
        self.reject_next = None
        self.word_taps = iter(())
        self.words = iter(())
        self.menu_choice = None

    def gestures(self, event):
        actions = event.get("actions", [])
        if self.reject_next and "reject" in actions:
            rejection = self.reject_next
            self.reject_next = None
            return rejection
        if "accept" in actions:
            return b'{"event":"accept"}\n'

        screen = event["screen"]
        if screen == "trinary_choice":
            self.word_taps = iter(WORD_TAPS)
            self.menu_choice = "0"  # BIP85 index
            return FORWARD
        if screen == "enter_string":
            self.menu_choice = "tide"  # Last recovery word
            keys = {"L": tap("bottom", 10), "M": SELECT, "R": FORWARD}
            return b"".join(keys[key] for key in next(self.word_taps)) + NEXT
        if screen == "menu_item" and self.menu_choice is not None:
            if event["text"] == self.menu_choice:
                self.menu_choice = None
                return SELECT
            return FORWARD
        if screen == "show_mnemonic":
            words = event["words"].split()
            self.words = iter(words)
            return FORWARD * (len(words) - 1) + tap("top", 210)
        if screen == "quiz_mnemonic_word":
            return FORWARD * event["choices"].split().index(next(self.words)) + SELECT
        return b""
