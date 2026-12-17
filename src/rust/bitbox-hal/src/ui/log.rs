// SPDX-License-Identifier: Apache-2.0

use super::{ConfirmParams, MAX_CONFIRM_BODY_SIZE};
use core::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

#[macro_export]
macro_rules! log_screen {
    ($event:ident($($arg:expr),* $(,)?)) => {
        $crate::ui::log::$event($($arg),*)
    };
}

#[cfg(feature = "simulator")]
pub const TARGET: &str = "simulator::screen";

macro_rules! screen {
    ($name:expr $(, $field:ident)* $(; $($key:ident = $value:expr),* $(,)?)?) => {
        #[cfg(feature = "simulator")]
        tracing::info!(target: TARGET, screen = $name $(, $field)* $($(, $key = $value)*)?);
        #[cfg(not(feature = "simulator"))]
        rtt_target::rprintln!(
            concat!("INFO screen={}" $(, " ", stringify!($field), "={}")*),
            $name $(, $field)*
        );
    };
}

pub fn confirm(params: &ConfirmParams<'_>) {
    let truncated;
    let body = if params.body.len() > MAX_CONFIRM_BODY_SIZE {
        let end = params.body.floor_char_boundary(MAX_CONFIRM_BODY_SIZE);
        truncated = alloc::format!("{}...", &params.body[..end]);
        truncated.as_str()
    } else {
        params.body
    };
    let ConfirmParams {
        title,
        longtouch,
        scrollable,
        accept_only,
        accept_is_nextarrow,
        display_size,
        ..
    } = params;
    #[cfg(feature = "simulator")]
    let args = &params.id.args;
    screen!(
        "confirm",
        title,
        body,
        longtouch,
        scrollable,
        accept_only,
        accept_is_nextarrow,
        display_size;
        id = params.id.name,
        value = args.get("value").filter(|_| params.body.len() <= MAX_CONFIRM_BODY_SIZE),
        index = args.get("index"),
        count = args.get("count"),
        role = args.get("role"),
        coin = args.get("coin"),
        threshold = args.get("threshold"),
        encoding = args.get("encoding"),
        percent = args.get("percent"),
        basis = args.get("basis"),
    );
}

pub fn status(body: &str, success: bool, _id: &super::ScreenId) {
    screen!("status", body, success; id = _id.name);
}

pub fn waiting(message: &str) {
    screen!("waiting", message);
}

pub fn enter_string(params: &super::EnterStringParams<'_>, can_cancel: super::CanCancel) {
    let title = params.title;
    let hidden = params.hide;
    let wordlist = params.wordlist.is_some();
    let longtouch = params.longtouch;
    let can_cancel = matches!(can_cancel, super::CanCancel::Yes);
    let pin = params.pin;
    let passphrase = params.passphrase;
    screen!(
        "enter_string",
        title,
        hidden,
        wordlist,
        longtouch,
        can_cancel,
        pin,
        passphrase
    );
}

// BitBox02 firmware disables Debug formatting, so RTT needs Display values.
#[cfg(not(feature = "simulator"))]
fn label(value: Option<&str>) -> &str {
    value.unwrap_or_default()
}

#[cfg(feature = "simulator")]
fn label(value: Option<&str>) -> Option<&str> {
    value
}

pub fn menu(title: Option<&str>, words: &[&str]) {
    let count = words.len();
    let title = label(title);
    screen!("menu", title, count);
    for (index, text) in words.iter().enumerate() {
        screen!("menu_item", index, text);
    }
}

pub fn choice(message: &str, left: Option<&str>, middle: Option<&str>, right: Option<&str>) {
    let [left, middle, right] = [left, middle, right].map(label);
    screen!("trinary_choice", message, left, middle, right);
}

pub fn show_mnemonic(words: &[&str]) {
    let count = words.len();
    let words = Zeroizing::new(words.join(" "));
    let words = words.as_str();
    screen!("show_mnemonic", count, words);
}

pub fn quiz_mnemonic_word(word_idx: usize, num_words: usize, choices: &[&str]) {
    let choices = Zeroizing::new(choices.join(" "));
    let choices = choices.as_str();
    screen!("quiz_mnemonic_word", word_idx, num_words, choices);
}

pub fn recipient(recipient: &str, amount: &str, _transfer: &super::SelfTransfer) {
    #[cfg(feature = "simulator")]
    let recipient = _transfer.address.as_deref().unwrap_or(recipient);
    screen!("recipient", recipient, amount;
        self_transfer = _transfer.address.is_some(),
        account = _transfer.account.as_deref(),
    );
}

pub fn swap(title: &str, from: &str, to: &str) {
    screen!("swap", title, from, to);
}

pub fn total_fee(total: &str, fee: &str, longtouch: bool) {
    screen!("total_fee", total, fee, longtouch);
}

pub fn progress(title: &str) {
    screen!("progress", title);
}

pub fn progress_update(numerator: u32, denominator: u32) {
    screen!("progress_update", numerator, denominator);
}

pub fn print_screen(message: &str) {
    screen!("print_screen", message);
}

pub fn simple(screen: &'static str) {
    screen!(screen);
}

pub fn lockscreen(show: bool) {
    static SHOWING: AtomicBool = AtomicBool::new(false);
    if SHOWING.swap(show, Ordering::Relaxed) != show {
        simple(if show { "lockscreen" } else { "logo" });
    }
}
