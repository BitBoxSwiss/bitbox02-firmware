// SPDX-License-Identifier: Apache-2.0

use alloc::string::String;
use core::time::Duration;

#[cfg(any(
    feature = "simulator",
    all(debug_assertions, feature = "rtt", target_os = "none")
))]
pub mod log;

#[cfg(not(any(
    feature = "simulator",
    all(debug_assertions, feature = "rtt", target_os = "none")
)))]
#[macro_export]
macro_rules! log_screen {
    ($($args:tt)*) => {};
}

/// Maximum confirmation body length in bytes that can be displayed without truncation.
/// Longer bodies are truncated and suffixed with `...`.
/// Keep this in sync with `src/ui/components/label.h:MAX_LABEL_SIZE`.
pub const MAX_CONFIRM_BODY_SIZE: usize = 640;

/// English BIP39 words contain at most 8 ASCII bytes. Reserve space for 24 words and 23 separators
/// before writing any recovery words, avoiding reallocations that could leave unwiped copies.
pub const MAX_MNEMONIC_BYTES: usize = 24 * 8 + 23;

pub struct UserAbort;

/// How the user left a recovery-word entry screen without entering a word.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WordlistEntryAbort {
    /// A dedicated back control: return to the previous word.
    Back,
    /// A dedicated cancel control: abort the whole flow (the workflow asks for confirmation).
    Cancel,
    /// The UI offers a single abort control, so the workflow must ask the user what they meant.
    Unspecified,
}

/// How the user left a mnemonic-word confirmation (quiz) screen without picking a word.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MnemonicQuizAbort {
    /// Review all recovery words again (an extra menu choice on the BitBox02, the confirmed
    /// back button on the BitBox03).
    ShowWords,
    /// Abort the whole flow.
    Cancel,
}

#[derive(Copy, Clone, Default)]
pub enum ConfirmKind {
    #[default]
    Default,
    PairingCode,
    Passphrase,
    /// A coin address. The BitBox03 renders it in a monospace font; the BitBox02 ignores it.
    Address,
}

// Keep identifiers, argument formatting and storage out of device builds.
#[derive(Clone, Default)]
pub struct ScreenId {
    #[cfg(feature = "screen-ids")]
    pub name: Option<&'static str>,
    #[cfg(feature = "screen-ids")]
    pub args: alloc::collections::BTreeMap<&'static str, String>,
}

impl ScreenId {
    pub fn message_page(
        &self,
        _value: &str,
        _encoding: &str,
        _index: usize,
        _count: usize,
    ) -> Self {
        #[cfg(feature = "screen-ids")]
        if let Some(id) = self.name {
            return crate::screen_id!(
                id,
                value = _value,
                encoding = _encoding,
                index = _index,
                count = _count
            );
        }
        Self::default()
    }
}

#[cfg(feature = "screen-ids")]
#[macro_export]
macro_rules! screen_id {
    ($id:expr $(, $key:ident = $value:expr)* $(,)?) => {
        $crate::ui::ScreenId {
            name: Some($id),
            args: [$( (stringify!($key), alloc::string::ToString::to_string(&$value)) ),*].into(),
        }
    };
}

#[cfg(not(feature = "screen-ids"))]
#[macro_export]
macro_rules! screen_id {
    ($($args:tt)*) => {
        $crate::ui::ScreenId::default()
    };
}

#[derive(Default)]
pub struct SelfTransfer {
    #[cfg(feature = "screen-ids")]
    pub address: Option<String>,
    #[cfg(feature = "screen-ids")]
    pub account: Option<String>,
}

impl SelfTransfer {
    pub fn new(_address: &str, _account: Option<&str>) -> Self {
        Self {
            #[cfg(feature = "screen-ids")]
            address: Some(_address.into()),
            #[cfg(feature = "screen-ids")]
            account: _account.map(String::from),
        }
    }
}

#[derive(Default)]
pub struct ConfirmParams<'a> {
    pub id: ScreenId,
    /// The confirmation title of the screen. Max 200 chars, otherwise **panic**.
    pub title: &'a str,
    pub title_autowrap: bool,
    /// The confirmation body of the screen. UIs truncate bodies longer than
    /// [`MAX_CONFIRM_BODY_SIZE`].
    pub body: &'a str,
    pub kind: ConfirmKind,
    /// If true, the body is horizontally scrollable.
    pub scrollable: bool,
    /// If true, require the hold gesture to confirm instead of tap.
    pub longtouch: bool,
    /// If true, the user can only confirm, not reject.
    pub accept_only: bool,
    /// if true, the accept icon is a right arrow instead of a checkmark (indicating going to the
    /// "next" screen).
    pub accept_is_nextarrow: bool,
    /// Print the value of this variable in the corner. Will not print when 0
    pub display_size: usize,
}

#[derive(Default)]
pub struct EnterStringParams<'a> {
    /// The confirmation title of the screen. Max 200 chars, otherwise **panic**.
    pub title: &'a str,
    /// Currently specialized to the BIP39 wordlist: a list of BIP39 word indices. Can be extended if needed.
    pub wordlist: Option<&'a [u16]>,
    pub number_input: bool,
    pub hide: bool,
    pub special_chars: bool,
    pub longtouch: bool,
    pub default_to_digits: bool,
    /// The string being entered is a BIP39 passphrase. On the BitBox03 this renders a full
    /// QWERTY keyboard screen with a tap-to-confirm checkmark; the BitBox02 ignores it.
    pub passphrase: bool,
    /// The string being entered is the device unlock password. On the BitBox03 this renders a
    /// digits-only PIN keypad screen (titles show "PIN" instead of "password"); the BitBox02
    /// ignores it and keeps its full keyboard.
    pub pin: bool,
}

#[derive(Copy, Clone, Eq, PartialEq)]
pub enum TrinaryChoice {
    Left,
    Middle,
    Right,
}

#[derive(Copy, Clone)]
pub enum CanCancel {
    No,
    Yes,
}

pub trait Progress {
    /// Set progress as a fraction. `denominator` must be non-zero and
    /// `numerator <= denominator`.
    fn set_fraction(&mut self, numerator: u32, denominator: u32);
}

pub trait Empty {}

#[allow(async_fn_in_trait)]
pub trait Ui {
    type Progress: Progress;
    type Empty: Empty;
    type UnlockAnimation;

    /// Returns `Ok(())` if the user accepts, `Err(UserAbort)` if the user rejects.
    async fn confirm(&mut self, params: &ConfirmParams<'_>) -> Result<(), UserAbort>;

    /// Returns true if the default confirmation body font can render `c`.
    ///
    /// Control characters such as newlines are workflow-specific layout markers and are not
    /// considered font glyphs here.
    fn has_glyph(&self, c: char) -> bool;

    /// Returns `Ok(())` if the user accepts the swap, `Err(UserAbort)` if the user rejects it.
    async fn confirm_swap(&mut self, title: &str, from: &str, to: &str) -> Result<(), UserAbort>;

    async fn verify_recipient(&mut self, recipient: &str, amount: &str) -> Result<(), UserAbort> {
        self.verify_recipient_with_transfer(recipient, amount, SelfTransfer::default())
            .await
    }

    async fn verify_recipient_with_transfer(
        &mut self,
        recipient: &str,
        amount: &str,
        transfer: SelfTransfer,
    ) -> Result<(), UserAbort>;

    async fn verify_total_fee(
        &mut self,
        total: &str,
        fee: &str,
        longtouch: bool,
    ) -> Result<(), UserAbort>;

    fn unlock_animation_create(&mut self) -> Self::UnlockAnimation;

    async fn unlock_animation_play(&mut self, animation: Self::UnlockAnimation);

    async fn status(&mut self, body: &str, status_success: bool) {
        self.status_with_id(body, status_success, ScreenId::default())
            .await
    }

    async fn status_with_id(&mut self, body: &str, status_success: bool, id: ScreenId);

    /// Display a message without controls until this future is dropped. Dropping it removes
    /// the screen, including when the enclosing workflow is cancelled.
    async fn waiting(&mut self, message: &str);

    /// Demo/testing only: show a screen with all navigation icon buttons. Defaults to a no-op so
    /// only platforms that implement it (BitBox03) do anything.
    async fn show_demo_nav_buttons(&mut self) {}

    /// Render a debug/error message directly to the screen.
    /// If `duration` is zero, the message remains visible indefinitely.
    fn print_screen(&mut self, duration: Duration, msg: &str);

    /// Switches the waiting screen from the lockscreen (as described in
    /// [`crate::system::System::startup`]) to the BitBox logo.
    fn switch_to_logo(&mut self);

    /// Reset the UI screen stack to an empty state.
    ///
    /// This is be called when starting a fresh high-level session (when starting a new noise
    /// handshake) so stale screens from an interrupted previous session do not remain visible.
    ///
    /// Implementations should clear all currently stacked UI components and leave the UI in its
    /// default waiting state.
    fn reset(&mut self);

    fn progress_create(&mut self, title: &str) -> Self::Progress;

    fn empty_create(&mut self) -> Self::Empty;

    /// If `can_cancel` is `Yes`, the workflow can be cancelled.
    /// If it is `No`, the result is always `Ok(())`.
    /// If `preset` is not empty, it must be part of `params.wordlist` and will be pre-entered.
    async fn enter_string(
        &mut self,
        params: &EnterStringParams<'_>,
        can_cancel: CanCancel,
        preset: &str,
    ) -> Result<zeroize::Zeroizing<String>, UserAbort>;

    /// Enter one recovery word from `wordlist`. Like
    /// [`Ui::enter_string`], but the error reports how the user left the screen, so a UI with
    /// separate back and cancel controls (BitBox03) lets the mnemonic workflow go straight back
    /// to the previous word. The default delegates to `enter_string`, whose single abort maps
    /// to [`WordlistEntryAbort::Unspecified`] (BitBox02): the workflow then asks what the user
    /// meant. Recovery-word entry always allows aborting.
    async fn enter_wordlist_word(
        &mut self,
        title: &str,
        wordlist: &[u16],
        preset: &str,
    ) -> Result<zeroize::Zeroizing<String>, WordlistEntryAbort> {
        let params = EnterStringParams {
            title,
            wordlist: Some(wordlist),
            ..Default::default()
        };
        self.enter_string(&params, CanCancel::Yes, preset)
            .await
            .map_err(|UserAbort| WordlistEntryAbort::Unspecified)
    }

    async fn insert_sdcard(&mut self) -> Result<(), UserAbort>;

    /// Returns the index of the word chosen by the user.
    async fn menu(&mut self, words: &[&str], title: Option<&str>) -> Result<u8, UserAbort>;

    async fn trinary_choice(
        &mut self,
        message: &str,
        label_left: Option<&str>,
        label_middle: Option<&str>,
        label_right: Option<&str>,
    ) -> TrinaryChoice;

    /// Display the BIP39 mnemonic to the user.
    async fn show_mnemonic(&mut self, words: &[&str]) -> Result<(), UserAbort>;

    /// Display these BIP39 mnemonic word choices to the user as part of the quiz to confirm the
    /// user backed up the mnemonic correctly. The user must pick the choice matching word
    /// `word_idx` (0-based, of `num_words`); the picked index is returned. Instead of picking a
    /// word the user can leave the screen as reported by [`MnemonicQuizAbort`]; which of those
    /// controls exist is up to the UI.
    async fn quiz_mnemonic_word(
        &mut self,
        choices: &[&str],
        word_idx: usize,
        num_words: usize,
    ) -> Result<u8, MnemonicQuizAbort>;
}
