// SPDX-License-Identifier: Apache-2.0

extern crate std;

use alloc::{collections::VecDeque, string::String};
use core::cell::RefCell;
use tracing::field;
use zeroize::Zeroizing;

// Left, middle and right taps up to autocomplete for the test wallet's first 23 words.
const WORD_TAPS: &str = include_str!("../../../../test/simulator/word-taps.txt");

#[derive(Default)]
struct Input {
    taps: VecDeque<u8>,
    next_word: usize,
    index: usize,
    words: Zeroizing<String>,
}

impl Input {
    fn select(&mut self, index: usize) {
        self.taps.extend(core::iter::repeat_n(b'R', index));
        self.taps.push_back(b'M');
    }
}

impl field::Visit for Input {
    fn record_str(&mut self, field: &field::Field, value: &str) {
        match (field.name(), value) {
            ("right", "24") => {
                self.next_word = 0;
                self.taps.push_back(b'R');
            }
            ("text", "tide") if self.next_word == 23 => {
                self.select(self.index);
                self.next_word = 0;
            }
            ("words", words) => {
                self.words = Zeroizing::new(words.into());
                self.taps.extend(core::iter::repeat_n(
                    b'R',
                    words.split_whitespace().count() - 1,
                ));
            }
            ("choices", choices) => {
                let mut words = self.words.split_whitespace();
                let word = words.nth(self.index).unwrap();
                let index = choices
                    .split_whitespace()
                    .position(|choice| choice == word)
                    .unwrap();
                if words.next().is_none() {
                    self.words = Zeroizing::default();
                }
                self.select(index);
            }
            _ => {}
        }
    }

    fn record_bool(&mut self, field: &field::Field, value: bool) {
        if field.name() == "wordlist" && value {
            let line = WORD_TAPS.lines().nth(self.next_word).unwrap();
            let (_, taps) = line.split_once(' ').unwrap();
            self.taps.extend(taps.bytes());
            self.next_word += 1;
        }
    }

    fn record_u64(&mut self, field: &field::Field, value: u64) {
        if matches!(field.name(), "index" | "word_idx") {
            self.index = value as usize;
        }
    }

    fn record_debug(&mut self, _: &field::Field, _: &dyn core::fmt::Debug) {}
}

std::thread_local! {
    static INPUT: RefCell<Input> = RefCell::new(Input::default());
}

pub fn on_screen(event: &tracing::Event<'_>) {
    INPUT.with_borrow_mut(|input| event.record(input));
}

// The screen event is logged before the component is pushed. Send taps from the C loop.
#[unsafe(no_mangle)]
pub extern "C" fn rust_simulator_next_bottom_tap() -> u8 {
    match INPUT.with_borrow_mut(|input| input.taps.pop_front()) {
        Some(b'L') => 10,
        Some(b'M') => 128,
        Some(b'R') => 240,
        None => 0,
        _ => unreachable!(),
    }
}
