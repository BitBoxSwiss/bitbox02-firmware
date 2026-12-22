// SPDX-License-Identifier: Apache-2.0

use crate::hal::Ui;
use crate::hal::ui::{
    CanCancel, ConfirmKind, ConfirmParams, Empty, EnterStringParams, MnemonicQuizAbort, Progress,
    TrinaryChoice, UserAbort, WordlistEntryAbort,
};

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;

#[derive(Debug, Eq, PartialEq, Clone)]
pub enum Screen {
    Confirm {
        title: String,
        body: String,
        longtouch: bool,
    },
    TotalFee {
        total: String,
        fee: String,
        longtouch: bool,
    },
    Swap {
        title: String,
        from: String,
        to: String,
    },
    Recipient {
        recipient: String,
        amount: String,
    },
    Status {
        body: String,
        success: bool,
    },
    PrintScreen {
        message: String,
        duration: Duration,
    },
    ShowMnemonic {
        words: Vec<String>,
    },
    QuizMnemonicWord {
        word_idx: usize,
        num_words: usize,
        choices: Vec<String>,
        response: Result<u8, MnemonicQuizAbort>,
    },
    UnlockAnimationPaused,
    UnlockAnimationPlayed,
    More,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct ProgressScreen {
    pub title: String,
    pub values: Vec<(u32, u32)>,
}

type EnterStringCb<'a> = Box<dyn FnMut(&EnterStringParams<'_>) -> Result<String, UserAbort> + 'a>;
type EnterStringAsyncCb<'a> = Box<
    dyn FnMut(
            &EnterStringParams<'_>,
        ) -> core::pin::Pin<
            Box<dyn core::future::Future<Output = Result<String, UserAbort>> + 'a>,
        > + 'a,
>;
type EnterWordlistWordCb<'a> =
    Box<dyn FnMut(&EnterStringParams<'_>) -> Result<String, WordlistEntryAbort> + 'a>;
type HasGlyphCb<'a> = Box<dyn Fn(char) -> bool + 'a>;
type MenuCb<'a> = Box<dyn FnMut(&[&str], Option<&str>) -> Result<u8, UserAbort> + 'a>;
type TrinaryChoiceCb<'a> =
    Box<dyn FnMut(&str, Option<&str>, Option<&str>, Option<&str>) -> TrinaryChoice + 'a>;

/// A Ui implementation for unit tests. Collects all screens and provides helper functions
/// to verify them.
pub struct TestingUi<'a> {
    _abort_nth: Option<usize>,
    pub screens: Vec<Screen>,
    pub confirm_display_sizes: Vec<usize>,
    pub confirm_scrollable: Vec<bool>,
    pub confirm_qr_codes: Vec<Option<String>>,
    progress_screens: Rc<RefCell<Vec<ProgressScreen>>>,
    _enter_string_async: Option<EnterStringAsyncCb<'a>>,
    _enter_wordlist_word: Option<EnterWordlistWordCb<'a>>,
    _has_glyph: Option<HasGlyphCb<'a>>,
    _menu: Option<MenuCb<'a>>,
    _trinary_choice: Option<TrinaryChoiceCb<'a>>,
    _confirm_word_responses: VecDeque<Result<u8, MnemonicQuizAbort>>,
}

pub struct TestingProgress {
    progress_screens: Rc<RefCell<Vec<ProgressScreen>>>,
    index: usize,
}

impl Progress for TestingProgress {
    fn set_fraction(&mut self, numerator: u32, denominator: u32) {
        self.progress_screens.borrow_mut()[self.index]
            .values
            .push((numerator, denominator));
    }
}

pub struct NoopEmpty;

impl Empty for NoopEmpty {}

pub struct NoopUnlockAnimation;

impl Ui for TestingUi<'_> {
    type Progress = TestingProgress;
    type Empty = NoopEmpty;
    type UnlockAnimation = NoopUnlockAnimation;

    fn progress_create(&mut self, title: &str) -> Self::Progress {
        let index = {
            let mut progress_screens = self.progress_screens.borrow_mut();
            progress_screens.push(ProgressScreen {
                title: title.into(),
                values: vec![],
            });
            progress_screens.len() - 1
        };
        TestingProgress {
            progress_screens: self.progress_screens.clone(),
            index,
        }
    }

    fn empty_create(&mut self) -> Self::Empty {
        NoopEmpty
    }

    fn unlock_animation_create(&mut self) -> Self::UnlockAnimation {
        self.screens.push(Screen::UnlockAnimationPaused);
        NoopUnlockAnimation
    }

    async fn unlock_animation_play(&mut self, _animation: Self::UnlockAnimation) {
        self.screens.push(Screen::UnlockAnimationPlayed);
    }

    async fn confirm(&mut self, params: &ConfirmParams<'_>) -> Result<(), UserAbort> {
        self.confirm_display_sizes.push(params.display_size);
        self.confirm_scrollable.push(params.scrollable);
        self.confirm_qr_codes.push(match params.kind {
            ConfirmKind::ReceiveAddress(address) => Some(address.into()),
            _ => None,
        });
        self.screens.push(Screen::Confirm {
            title: params.title.into(),
            body: params.body.into(),
            longtouch: params.longtouch,
        });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            return Err(UserAbort);
        }
        Ok(())
    }

    fn has_glyph(&self, c: char) -> bool {
        if let Some(has_glyph) = self._has_glyph.as_ref() {
            return has_glyph(c);
        }
        matches!(c, '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{17f}')
    }

    async fn confirm_swap(&mut self, title: &str, from: &str, to: &str) -> Result<(), UserAbort> {
        self.screens.push(Screen::Swap {
            title: title.into(),
            from: from.into(),
            to: to.into(),
        });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            return Err(UserAbort);
        }
        Ok(())
    }

    async fn verify_recipient(&mut self, recipient: &str, amount: &str) -> Result<(), UserAbort> {
        self.screens.push(Screen::Recipient {
            recipient: recipient.into(),
            amount: amount.into(),
        });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            return Err(UserAbort);
        }
        Ok(())
    }

    async fn verify_total_fee(
        &mut self,
        total: &str,
        fee: &str,
        longtouch: bool,
    ) -> Result<(), UserAbort> {
        self.screens.push(Screen::TotalFee {
            total: total.into(),
            fee: fee.into(),
            longtouch,
        });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            return Err(UserAbort);
        }
        Ok(())
    }

    async fn status(&mut self, body: &str, status_success: bool) {
        self.screens.push(Screen::Status {
            body: body.into(),
            success: status_success,
        });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            panic!("canot abort status screen");
        }
    }

    fn print_screen(&mut self, duration: Duration, msg: &str) {
        self.screens.push(Screen::PrintScreen {
            message: msg.into(),
            duration,
        });
    }

    async fn waiting(&mut self, message: &str) {
        self.screens.push(Screen::PrintScreen {
            message: message.into(),
            duration: Duration::ZERO,
        });
        core::future::pending::<()>().await;
    }

    fn switch_to_logo(&mut self) {}

    fn reset(&mut self) {}

    async fn enter_string(
        &mut self,
        params: &EnterStringParams<'_>,
        _can_cancel: CanCancel,
        _preset: &str,
    ) -> Result<zeroize::Zeroizing<String>, UserAbort> {
        self._enter_string_async.as_mut().unwrap()(params)
            .await
            .map(zeroize::Zeroizing::new)
    }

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
        match self._enter_wordlist_word.as_mut() {
            Some(cb) => cb(&params).map(zeroize::Zeroizing::new),
            // Mirror the trait default: a single abort control reports an unspecified abort.
            None => self
                .enter_string(&params, CanCancel::Yes, preset)
                .await
                .map_err(|UserAbort| WordlistEntryAbort::Unspecified),
        }
    }

    async fn insert_sdcard(&mut self) -> Result<(), UserAbort> {
        Ok(())
    }

    async fn menu(&mut self, words: &[&str], title: Option<&str>) -> Result<u8, UserAbort> {
        self._menu.as_mut().unwrap()(words, title)
    }

    async fn trinary_choice(
        &mut self,
        message: &str,
        label_left: Option<&str>,
        label_middle: Option<&str>,
        label_right: Option<&str>,
    ) -> TrinaryChoice {
        self._trinary_choice.as_mut().unwrap()(message, label_left, label_middle, label_right)
    }

    async fn show_mnemonic(&mut self, words: &[&str]) -> Result<(), UserAbort> {
        let words: Vec<String> = words.iter().map(|word| (*word).into()).collect();
        self.screens.push(Screen::ShowMnemonic { words });
        if self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() - 1 == n)
        {
            return Err(UserAbort);
        }
        Ok(())
    }

    async fn quiz_mnemonic_word(
        &mut self,
        choices: &[&str],
        word_idx: usize,
        num_words: usize,
    ) -> Result<u8, MnemonicQuizAbort> {
        let response = self._confirm_word_responses.pop_front().unwrap_or_else(|| {
            panic!("quiz_mnemonic_word called without queued response; use push_quiz_choice")
        });

        // When `abort_nth` fires on this screen, record the cancel the workflow actually
        // receives, not the queued response it never saw.
        let abort = self
            ._abort_nth
            .as_ref()
            .is_some_and(|&n| self.screens.len() == n);
        let response = if abort {
            Err(MnemonicQuizAbort::Cancel)
        } else {
            response
        };

        self.screens.push(Screen::QuizMnemonicWord {
            word_idx,
            num_words,
            choices: choices.iter().map(|choice| (*choice).into()).collect(),
            response,
        });

        if let Ok(selected) = response
            && selected as usize >= choices.len()
        {
            panic!(
                "quiz choice {} out of bounds for {} choices",
                selected,
                choices.len()
            );
        }

        response
    }
}

impl<'a> TestingUi<'a> {
    pub fn new() -> Self {
        Self {
            screens: vec![],
            confirm_display_sizes: vec![],
            confirm_scrollable: vec![],
            confirm_qr_codes: vec![],
            progress_screens: Rc::new(RefCell::new(vec![])),
            _abort_nth: None,
            _enter_string_async: None,
            _enter_wordlist_word: None,
            _has_glyph: None,
            _menu: None,
            _trinary_choice: None,
            _confirm_word_responses: VecDeque::new(),
        }
    }

    pub fn progress_screens(&self) -> Vec<ProgressScreen> {
        self.progress_screens.borrow().clone()
    }

    /// Make the `n`-th workflow (0-indexed) fail with a user abort. If that workflow cannot be
    /// aborted, there will be panic.
    pub fn abort_nth(&mut self, n: usize) {
        self._abort_nth = Some(n);
    }

    pub fn contains_confirm(&self, confirm_title: &str, confirm_body: &str) -> bool {
        self.screens.iter().any(|screen| match screen {
            Screen::Confirm { title, body, .. } => title == confirm_title && body == confirm_body,
            _ => false,
        })
    }

    pub fn set_enter_string(&mut self, mut cb: EnterStringCb<'a>) {
        self.set_enter_string_async(Box::new(move |params| {
            Box::pin(core::future::ready(cb(params)))
        }));
    }

    pub fn set_enter_string_async(&mut self, cb: EnterStringAsyncCb<'a>) {
        self._enter_string_async = Some(cb);
    }

    pub fn set_enter_wordlist_word(&mut self, cb: EnterWordlistWordCb<'a>) {
        self._enter_wordlist_word = Some(cb);
    }

    pub fn remove_enter_string(&mut self) {
        self._enter_string_async = None;
    }

    pub fn set_has_glyph(&mut self, cb: Box<dyn Fn(char) -> bool + 'a>) {
        self._has_glyph = Some(cb);
    }

    pub fn set_menu(&mut self, cb: MenuCb<'a>) {
        self._menu = Some(cb);
    }

    pub fn remove_menu(&mut self) {
        self._menu = None;
    }

    pub fn set_trinary_choice(&mut self, cb: TrinaryChoiceCb<'a>) {
        self._trinary_choice = Some(cb);
    }

    pub fn remove_trinary_choice(&mut self) {
        self._trinary_choice = None;
    }

    pub fn push_quiz_choice(&mut self, selected: u8) {
        self._confirm_word_responses.push_back(Ok(selected));
    }

    /// Script leaving the next word-confirmation screen without picking a word.
    pub fn push_quiz_abort(&mut self, abort: MnemonicQuizAbort) {
        self._confirm_word_responses.push_back(Err(abort));
    }

    fn u16_to_rand(value: u16) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0] = (value >> 8) as u8;
        out[1] = value as u8;
        out
    }

    /// Push one mocked 16-bit random value in the format consumed by
    /// `workflow::mnemonic::create_random_unique_words()` (its local `rand16`
    /// helper reads the first two bytes big-endian).
    pub fn mock_next_u16(random: &mut super::TestingRandom, value: u16) {
        random.mock_next(Self::u16_to_rand(value));
    }

    /// Configure random values for one `create_random_unique_words()` call so that
    /// the correct answer is placed at choice index 2 in a 5-entry list.
    pub fn prepare_mnemonic_quiz_word_random(random: &mut super::TestingRandom) {
        for value in [2u16, 0, 1, 2, 3] {
            Self::mock_next_u16(random, value);
        }
    }

    /// Configure deterministic random inputs and quiz responses for
    /// `workflow::mnemonic::show_and_confirm_mnemonic`.
    /// This prepares the quiz so the correct answer is always at choice index 2.
    pub fn prepare_show_and_confirm_mnemonic(
        &mut self,
        random: &mut super::TestingRandom,
        num_words: usize,
    ) {
        for _ in 0..num_words {
            Self::prepare_mnemonic_quiz_word_random(random);
            self.push_quiz_choice(2);
        }
    }

    /// Configure inputs for `workflow::mnemonic::get()` with a 24-word mnemonic.
    /// This also wraps an existing `enter_string` callback for non-mnemonic prompts,
    /// e.g. password entry in higher-level workflows.
    pub fn prepare_get_mnemonic_24_words(&mut self, words: &[&str]) {
        assert_eq!(words.len(), 24, "expected exactly 24 words");
        let words: Vec<String> = words.iter().map(|word| (*word).into()).collect();
        let mut first_words: VecDeque<String> = words[..23].iter().cloned().collect();
        let last_word = words[23].clone();
        let mut fallback_enter_string = self._enter_string_async.take();

        self.set_trinary_choice(Box::new(
            |message, label_left, label_middle, label_right| {
                assert_eq!(message, "How many words?");
                assert_eq!(label_left, Some("12"));
                assert_eq!(label_middle, None);
                assert_eq!(label_right, Some("24"));
                TrinaryChoice::Right
            },
        ));

        self.set_menu(Box::new(move |menu_words, title| {
            assert_eq!(title, Some("24 of 24"));
            Ok(menu_words
                .iter()
                .position(|word| *word == last_word.as_str())
                .unwrap()
                .try_into()
                .unwrap())
        }));

        self.set_enter_string_async(Box::new(move |params| {
            if params.wordlist.is_some() && params.title.ends_with(" of 24") {
                let word = first_words
                    .pop_front()
                    .expect("too many mnemonic word entries");
                return Box::pin(core::future::ready(Ok(word)));
            }
            if let Some(ref mut fallback) = fallback_enter_string {
                return fallback(params);
            }
            panic!("unexpected enter_string call: {}", params.title);
        }));
    }

    /// Assert screens emitted by `workflow::mnemonic::show_and_confirm_mnemonic()`.
    pub fn assert_show_and_confirm_mnemonic_screens(screens: &[Screen], words: &[&str]) {
        assert_eq!(
            screens[0],
            Screen::Confirm {
                title: "".into(),
                body: format!("{} words follow", words.len()),
                longtouch: false
            }
        );
        assert_eq!(
            screens[1],
            Screen::ShowMnemonic {
                words: words.iter().map(|word| (*word).into()).collect()
            }
        );
        assert_eq!(
            screens[2],
            Screen::Confirm {
                title: "".into(),
                body: "Please confirm\neach word".into(),
                longtouch: false
            }
        );

        for (expected_word_idx, expected_word) in words.iter().enumerate() {
            match &screens[3 + expected_word_idx] {
                Screen::QuizMnemonicWord {
                    word_idx,
                    num_words,
                    choices,
                    response,
                } => {
                    assert_eq!(*response, Ok(2));
                    assert_eq!(*word_idx, expected_word_idx);
                    assert_eq!(*num_words, words.len());
                    assert_eq!(choices[2], *expected_word);
                }
                _ => panic!("unexpected screen"),
            }
        }
        assert_eq!(screens.len(), words.len() + 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::Ui;

    #[async_test::test]
    async fn test_quiz_choices_queue() {
        let mut ui = TestingUi::new();
        ui.push_quiz_choice(1);
        assert!(matches!(
            ui.quiz_mnemonic_word(&["a", "b", "c"], 0, 24).await,
            Ok(1)
        ));
    }

    #[async_test::test]
    async fn test_quiz_choice_records_screen() {
        let mut ui = TestingUi::new();
        ui.push_quiz_choice(2);
        assert!(matches!(
            ui.quiz_mnemonic_word(&["x", "bar", "y"], 1, 12).await,
            Ok(2)
        ));
        assert_eq!(
            ui.screens,
            vec![Screen::QuizMnemonicWord {
                word_idx: 1,
                num_words: 12,
                choices: vec!["x".into(), "bar".into(), "y".into()],
                response: Ok(2),
            }]
        );
    }

    #[async_test::test]
    async fn test_quiz_abort_is_returned() {
        let mut ui = TestingUi::new();
        ui.push_quiz_abort(MnemonicQuizAbort::ShowWords);
        assert_eq!(
            ui.quiz_mnemonic_word(&["a"], 1, 12).await,
            Err(MnemonicQuizAbort::ShowWords)
        );
    }

    /// The exact boundary: with one choice, index 1 is already out of bounds.
    #[async_test::test]
    #[should_panic(expected = "quiz choice 1 out of bounds for 1 choices")]
    async fn test_quiz_choice_out_of_bounds_panics() {
        let mut ui = TestingUi::new();
        ui.push_quiz_choice(1);
        let _ = ui.quiz_mnemonic_word(&["a"], 0, 24).await;
    }

    /// `abort_nth` on a quiz screen returns Cancel and records that cancel, not the queued
    /// response the workflow never saw.
    #[async_test::test]
    async fn test_quiz_abort_nth_records_the_cancel() {
        let mut ui = TestingUi::new();
        ui.abort_nth(0);
        ui.push_quiz_choice(2);
        assert_eq!(
            ui.quiz_mnemonic_word(&["a", "b", "c"], 0, 24).await,
            Err(MnemonicQuizAbort::Cancel)
        );
        assert!(matches!(
            ui.screens[0],
            Screen::QuizMnemonicWord {
                response: Err(MnemonicQuizAbort::Cancel),
                ..
            }
        ));
    }

    #[async_test::test]
    #[should_panic(expected = "quiz_mnemonic_word called without queued response")]
    async fn test_quiz_choice_without_state_panics() {
        let mut ui = TestingUi::new();
        let _ = ui.quiz_mnemonic_word(&["a"], 0, 24).await;
    }

    #[async_test::test]
    async fn test_confirm_swap_records_screen() {
        let mut ui = TestingUi::new();
        assert!(matches!(
            ui.confirm_swap("Swap", "1 BTC", "2 ETH").await,
            Ok(())
        ));
        assert_eq!(
            ui.screens,
            vec![Screen::Swap {
                title: "Swap".into(),
                from: "1 BTC".into(),
                to: "2 ETH".into(),
            }]
        );
    }

    #[async_test::test]
    async fn test_confirm_swap_abort() {
        let mut ui = TestingUi::new();
        ui.abort_nth(0);
        assert!(matches!(
            ui.confirm_swap("Swap", "1 BTC", "2 ETH").await,
            Err(UserAbort)
        ));
    }

    #[async_test::test]
    async fn test_verify_recipient_address() {
        let mut ui = TestingUi::new();
        assert!(
            ui.verify_recipient_address(None, "address", "1 BTC")
                .await
                .is_ok()
        );
        assert!(
            ui.verify_recipient_address(Some("prefix"), "address", "1 BTC")
                .await
                .is_ok()
        );
        assert_eq!(
            ui.screens,
            vec![
                Screen::Recipient {
                    recipient: "address".into(),
                    amount: "1 BTC".into(),
                },
                Screen::Recipient {
                    recipient: "prefix: address".into(),
                    amount: "1 BTC".into(),
                },
            ]
        );
    }

    #[async_test::test]
    async fn test_unlock_animation_records_screen() {
        let mut ui = TestingUi::new();
        let animation = ui.unlock_animation_create();
        ui.unlock_animation_play(animation).await;
        assert_eq!(
            ui.screens,
            vec![Screen::UnlockAnimationPaused, Screen::UnlockAnimationPlayed]
        );
    }
}
