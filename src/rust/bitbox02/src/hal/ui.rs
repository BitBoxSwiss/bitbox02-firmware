// SPDX-License-Identifier: Apache-2.0

use alloc::string::{String, ToString};
use core::marker::PhantomData;
use core::time::Duration;

use alloc::vec::Vec;
use bitbox_hal::ui::{
    CanCancel, ConfirmKind, ConfirmParams, Empty as HalEmpty, EnterStringParams, MnemonicQuizAbort,
    Progress as HalProgress, TrinaryChoice, UserAbort,
};
use bitbox_hal::{Ui, log_screen};

pub struct BitBox02Ui<Timer = super::timer::BitBox02Timer> {
    _timer: PhantomData<Timer>,
}

pub struct BitBox02Progress {
    component: crate::ui::Component,
}

impl HalProgress for BitBox02Progress {
    fn set_fraction(&mut self, numerator: u32, denominator: u32) {
        log_screen!(progress_update(numerator, denominator));
        crate::ui::progress_set_fraction(&mut self.component, numerator, denominator);
    }
}

pub struct BitBox02Empty {
    _component: crate::ui::Component,
}

impl HalEmpty for BitBox02Empty {}

/// Appends the extra "review all words" choice for the mnemonic-word quiz menu and returns the
/// extended list together with that choice's index. The menu pages one choice per screen, so
/// reviewing the words is offered as a last menu entry rather than a dedicated control.
fn choices_with_show_words<'a>(choices: &[&'a str], back_to_words: &'a str) -> (Vec<&'a str>, u8) {
    let mut all = choices.to_vec();
    all.push(back_to_words);
    let show_words_idx = (all.len() - 1) as u8;
    (all, show_words_idx)
}

fn confirm_font(kind: ConfirmKind) -> crate::ui::Font {
    match kind {
        ConfirmKind::Default | ConfirmKind::Address => crate::ui::Font::Regular11,
        ConfirmKind::PairingCode => crate::ui::Font::Monogram16,
        ConfirmKind::Passphrase => crate::ui::Font::Password12,
    }
}

fn to_bitbox02_confirm_params<'a>(params: &'a ConfirmParams<'a>) -> crate::ui::ConfirmParams<'a> {
    crate::ui::ConfirmParams {
        title: params.title,
        title_autowrap: params.title_autowrap,
        body: params.body,
        font: confirm_font(params.kind),
        scrollable: params.scrollable,
        longtouch: params.longtouch,
        accept_only: params.accept_only,
        accept_is_nextarrow: params.accept_is_nextarrow,
        display_size: params.display_size,
    }
}

fn to_bitbox02_trinary_input_string_params<'a>(
    params: &'a EnterStringParams<'a>,
) -> crate::ui::TrinaryInputStringParams<'a> {
    crate::ui::TrinaryInputStringParams {
        title: params.title,
        wordlist: params.wordlist,
        number_input: params.number_input,
        hide: params.hide,
        special_chars: params.special_chars,
        longtouch: params.longtouch,
        default_to_digits: params.default_to_digits,
    }
}

fn to_hal_trinary_choice(choice: crate::ui::TrinaryChoice) -> TrinaryChoice {
    match choice {
        crate::ui::TrinaryChoice::TRINARY_CHOICE_LEFT => TrinaryChoice::Left,
        crate::ui::TrinaryChoice::TRINARY_CHOICE_MIDDLE => TrinaryChoice::Middle,
        crate::ui::TrinaryChoice::TRINARY_CHOICE_RIGHT => TrinaryChoice::Right,
    }
}

impl<Timer> BitBox02Ui<Timer> {
    pub const fn new() -> Self {
        Self {
            _timer: PhantomData,
        }
    }
}

impl<Timer: bitbox_hal::timer::Timer> BitBox02Ui<Timer> {
    async fn review_value(
        &mut self,
        title: &str,
        value: &str,
        longtouch: bool,
    ) -> Result<(), UserAbort> {
        self.confirm(&ConfirmParams {
            title,
            body: value,
            scrollable: true,
            longtouch,
            accept_is_nextarrow: !longtouch,
            ..Default::default()
        })
        .await
    }
}

impl<Timer> Default for BitBox02Ui<Timer> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Timer: bitbox_hal::timer::Timer> Ui for BitBox02Ui<Timer> {
    type Progress = BitBox02Progress;
    type Empty = BitBox02Empty;
    type UnlockAnimation = crate::ui::UnlockAnimation;

    fn progress_create(&mut self, title: &str) -> Self::Progress {
        log_screen!(progress(title));
        let mut component = crate::ui::progress_create(title);
        component.screen_stack_push();
        BitBox02Progress { component }
    }

    fn empty_create(&mut self) -> Self::Empty {
        log_screen!(simple("empty"));
        let mut component = crate::ui::empty_create();
        component.screen_stack_push();
        BitBox02Empty {
            _component: component,
        }
    }

    fn unlock_animation_create(&mut self) -> Self::UnlockAnimation {
        log_screen!(simple("unlock_animation"));
        crate::ui::unlock_animation_create()
    }

    #[inline(always)]
    async fn unlock_animation_play(&mut self, animation: Self::UnlockAnimation) {
        log_screen!(simple("unlock_animation_play"));
        animation.play().await
    }

    #[inline(always)]
    async fn confirm(&mut self, params: &ConfirmParams<'_>) -> Result<(), UserAbort> {
        log_screen!(confirm(params));
        let params = to_bitbox02_confirm_params(params);
        match crate::ui::confirm(&params).await {
            crate::ui::ConfirmResponse::Approved => Ok(()),
            crate::ui::ConfirmResponse::Cancelled => Err(UserAbort),
        }
    }

    fn has_glyph(&self, c: char) -> bool {
        confirm_font(ConfirmKind::Default).has_glyph(c)
    }

    #[inline(always)]
    async fn confirm_swap(&mut self, title: &str, from: &str, to: &str) -> Result<(), UserAbort> {
        if !crate::ui::transaction_amount_fits(from) || !crate::ui::transaction_amount_fits(to) {
            let language = crate::memory::get_device_language();
            let from_title = bitbox_i18n::format!(language, "{} from", &[title]);
            self.review_value(&from_title, from, false).await?;
            let to_title = bitbox_i18n::format!(language, "{} to", &[title]);
            return self.review_value(&to_title, to, false).await;
        }
        log_screen!(swap(title, from, to));
        match crate::ui::confirm_swap(title, from, to).await {
            crate::ui::ConfirmResponse::Approved => Ok(()),
            crate::ui::ConfirmResponse::Cancelled => Err(UserAbort),
        }
    }

    #[inline(always)]
    async fn verify_recipient_with_transfer(
        &mut self,
        recipient: &str,
        amount: &str,
        _transfer: bitbox_hal::ui::SelfTransfer,
    ) -> Result<(), UserAbort> {
        if !crate::ui::transaction_amount_fits(amount) {
            let title = bitbox_i18n::tr!(crate::memory::get_device_language(), "Amount");
            self.review_value(&title, amount, false).await?;
            let title = bitbox_i18n::tr!(crate::memory::get_device_language(), "Recipient");
            return self.review_value(&title, recipient, false).await;
        }
        log_screen!(recipient(recipient, amount, &_transfer));
        match crate::ui::confirm_transaction_address(amount, recipient).await {
            crate::ui::ConfirmResponse::Approved => Ok(()),
            crate::ui::ConfirmResponse::Cancelled => Err(UserAbort),
        }
    }

    #[inline(always)]
    async fn verify_total_fee(
        &mut self,
        total: &str,
        fee: &str,
        longtouch: bool,
    ) -> Result<(), UserAbort> {
        if !crate::ui::transaction_amount_fits(total) || !crate::ui::transaction_fee_fits(fee) {
            let title = bitbox_i18n::tr!(crate::memory::get_device_language(), "Total");
            self.review_value(&title, total, false).await?;
            let title = bitbox_i18n::tr!(crate::memory::get_device_language(), "Fee");
            return self.review_value(&title, fee, longtouch).await;
        }
        log_screen!(total_fee(total, fee, longtouch));
        match crate::ui::confirm_transaction_fee(total, fee, longtouch).await {
            crate::ui::ConfirmResponse::Approved => Ok(()),
            crate::ui::ConfirmResponse::Cancelled => Err(UserAbort),
        }
    }

    #[inline(always)]
    async fn status_with_id(
        &mut self,
        body: &str,
        status_success: bool,
        _id: bitbox_hal::ui::ScreenId,
    ) {
        log_screen!(status(body, status_success, &_id));
        let mut component = crate::ui::status_create(body, status_success);
        component.screen_stack_push();
        Timer::delay_for(Duration::from_millis(2000)).await;
    }

    async fn waiting(&mut self, message: &str) {
        log_screen!(waiting(message));
        let _no_screensaver = crate::screen_saver::ScreensaverInhibitor::new();
        let mut component = crate::ui::info_centered_create(message);
        component.screen_stack_push();
        core::future::pending::<()>().await;
    }

    fn print_screen(&mut self, duration: Duration, msg: &str) {
        log_screen!(print_screen(msg));
        crate::screen_clear();
        crate::ug_font_select_9x9();
        crate::ug_put_string(0, 0, msg);
        crate::ug_send_buffer();
        crate::delay(duration);
    }

    #[inline(always)]
    fn switch_to_logo(&mut self) {
        crate::ui::screen_process_waiting_switch_to_logo();
    }

    #[inline(always)]
    fn reset(&mut self) {
        crate::ui::screen_stack_pop_all();
    }

    #[inline(always)]
    async fn enter_string(
        &mut self,
        params: &EnterStringParams<'_>,
        can_cancel: CanCancel,
        preset: &str,
    ) -> Result<zeroize::Zeroizing<String>, UserAbort> {
        log_screen!(enter_string(params, can_cancel));
        let params = to_bitbox02_trinary_input_string_params(params);
        let can_cancel = match can_cancel {
            CanCancel::Yes => true,
            CanCancel::No => false,
        };
        crate::ui::trinary_input_string(&params, can_cancel, preset)
            .await
            .map_err(|_| UserAbort)
    }

    #[inline(always)]
    async fn insert_sdcard(&mut self) -> Result<(), UserAbort> {
        log_screen!(simple("insert_sdcard"));
        match crate::ui::sdcard().await {
            crate::ui::SdcardResponse::Inserted => Ok(()),
            crate::ui::SdcardResponse::Cancelled => Err(UserAbort),
        }
    }

    #[inline(always)]
    async fn menu(&mut self, words: &[&str], title: Option<&str>) -> Result<u8, UserAbort> {
        log_screen!(menu(title, words));
        match crate::ui::menu(crate::ui::MenuParams {
            words,
            title,
            select_word: true,
            continue_on_last: false,
            cancel_confirm_title: None,
        })
        .await
        {
            crate::ui::MenuResponse::SelectWord(choice_idx) => Ok(choice_idx),
            crate::ui::MenuResponse::ContinueOnLast => panic!("unexpected continue-on-last"),
            crate::ui::MenuResponse::Cancel => Err(UserAbort),
        }
    }

    #[inline(always)]
    async fn trinary_choice(
        &mut self,
        message: &str,
        label_left: Option<&str>,
        label_middle: Option<&str>,
        label_right: Option<&str>,
    ) -> TrinaryChoice {
        log_screen!(choice(message, label_left, label_middle, label_right));
        to_hal_trinary_choice(
            crate::ui::trinary_choice(message, label_left, label_middle, label_right).await,
        )
    }

    async fn show_mnemonic(&mut self, words: &[&str]) -> Result<(), UserAbort> {
        log_screen!(show_mnemonic(words));
        let cancel_confirm_title =
            bitbox_i18n::tr!(crate::memory::get_device_language(), "Recovery\nwords");
        match crate::ui::menu(crate::ui::MenuParams {
            words,
            title: None,
            select_word: false,
            continue_on_last: true,
            cancel_confirm_title: Some(&cancel_confirm_title),
        })
        .await
        {
            crate::ui::MenuResponse::ContinueOnLast => Ok(()),
            crate::ui::MenuResponse::SelectWord(_) => panic!("unexpected select-word"),
            crate::ui::MenuResponse::Cancel => Err(UserAbort),
        }
    }

    async fn quiz_mnemonic_word(
        &mut self,
        choices: &[&str],
        word_idx: usize,
        num_words: usize,
    ) -> Result<u8, MnemonicQuizAbort> {
        log_screen!(quiz_mnemonic_word(word_idx, num_words, choices));
        let language = crate::memory::get_device_language();
        let cancel_confirm_title = bitbox_i18n::tr!(language, "Recovery\nwords");
        let back_to_words = bitbox_i18n::tr!(language, "Back to\nrecovery words");
        let title = bitbox_i18n::format!(
            language,
            "{} of {}",
            &[&(word_idx + 1).to_string(), &num_words.to_string()],
        );
        let (choices, show_words_idx) = choices_with_show_words(choices, &back_to_words);
        match crate::ui::menu(crate::ui::MenuParams {
            words: &choices,
            title: Some(&title),
            select_word: true,
            continue_on_last: false,
            cancel_confirm_title: Some(&cancel_confirm_title),
        })
        .await
        {
            crate::ui::MenuResponse::SelectWord(choice_idx) if choice_idx == show_words_idx => {
                Err(MnemonicQuizAbort::ShowWords)
            }
            crate::ui::MenuResponse::SelectWord(choice_idx) => Ok(choice_idx),
            crate::ui::MenuResponse::ContinueOnLast => panic!("unexpected continue-on-last"),
            crate::ui::MenuResponse::Cancel => Err(MnemonicQuizAbort::Cancel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The "show words" menu entry must be the appended last choice; a wrong index would show
    /// the words when the user picked a (correct or wrong) word, or vice versa.
    #[test]
    fn test_choices_with_show_words() {
        for label in ["Back to\nrecovery words", "Review recovery words"] {
            let label = String::from(label);
            let (all, show_words_idx) = choices_with_show_words(&["a", "b", "c", "d", "e"], &label);
            assert_eq!(all, vec!["a", "b", "c", "d", "e", label.as_str()]);
            assert_eq!(show_words_idx, 5);
        }
    }

    #[test]
    fn test_confirm_font() {
        let cases = [
            (ConfirmKind::Default, crate::ui::Font::Regular11),
            (ConfirmKind::Address, crate::ui::Font::Regular11),
            (ConfirmKind::PairingCode, crate::ui::Font::Monogram16),
            (ConfirmKind::Passphrase, crate::ui::Font::Password12),
        ];
        for (input, expected) in cases {
            assert_eq!(confirm_font(input) as i32, expected as i32);
        }
    }

    #[test]
    fn test_has_glyph_uses_actual_bitbox02_font() {
        let ui: BitBox02Ui = BitBox02Ui::new();
        assert!(ui.has_glyph('A'));
        assert!(ui.has_glyph('ü'));
        assert!(!ui.has_glyph('ȑ'));
        assert!(!ui.has_glyph('\t'));
    }

    #[test]
    fn test_to_bitbox02_confirm_params() {
        let kinds = [
            (ConfirmKind::Default, crate::ui::Font::Regular11),
            (ConfirmKind::Address, crate::ui::Font::Regular11),
            (ConfirmKind::PairingCode, crate::ui::Font::Monogram16),
            (ConfirmKind::Passphrase, crate::ui::Font::Password12),
        ];
        for (kind, expected_font) in kinds {
            let input = ConfirmParams {
                id: Default::default(),
                title: "title",
                title_autowrap: true,
                body: "body",
                kind,
                scrollable: true,
                longtouch: true,
                accept_only: true,
                accept_is_nextarrow: true,
                display_size: 42,
            };
            let output = to_bitbox02_confirm_params(&input);
            assert_eq!(output.title, "title");
            assert!(output.title_autowrap);
            assert_eq!(output.body, "body");
            assert_eq!(output.font as i32, expected_font as i32);
            assert!(output.scrollable);
            assert!(output.longtouch);
            assert!(output.accept_only);
            assert!(output.accept_is_nextarrow);
            assert_eq!(output.display_size, 42);
        }
    }

    #[test]
    fn test_to_bitbox02_trinary_input_string_params() {
        let input_without_wordlist = EnterStringParams {
            title: "Enter",
            wordlist: None,
            number_input: true,
            hide: true,
            special_chars: true,
            longtouch: true,
            default_to_digits: true,
            // BitBox03-only rendering hints; the BitBox02 conversion drops them.
            passphrase: true,
            pin: true,
        };
        let output_without_wordlist =
            to_bitbox02_trinary_input_string_params(&input_without_wordlist);
        assert_eq!(output_without_wordlist.title, "Enter");
        assert!(output_without_wordlist.wordlist.is_none());
        assert!(output_without_wordlist.number_input);
        assert!(output_without_wordlist.hide);
        assert!(output_without_wordlist.special_chars);
        assert!(output_without_wordlist.longtouch);
        assert!(output_without_wordlist.default_to_digits);

        let wordlist = [1u16, 2, 3];
        let input_with_wordlist = EnterStringParams {
            title: "Seed",
            wordlist: Some(&wordlist),
            number_input: false,
            hide: false,
            special_chars: false,
            longtouch: false,
            default_to_digits: false,
            passphrase: false,
            pin: false,
        };
        let output_with_wordlist = to_bitbox02_trinary_input_string_params(&input_with_wordlist);
        assert_eq!(output_with_wordlist.title, "Seed");
        assert_eq!(output_with_wordlist.wordlist.unwrap(), wordlist.as_slice());
        assert!(!output_with_wordlist.number_input);
        assert!(!output_with_wordlist.hide);
        assert!(!output_with_wordlist.special_chars);
        assert!(!output_with_wordlist.longtouch);
        assert!(!output_with_wordlist.default_to_digits);
    }

    #[test]
    fn test_to_hal_trinary_choice() {
        let cases = [
            (
                crate::ui::TrinaryChoice::TRINARY_CHOICE_LEFT,
                TrinaryChoice::Left,
            ),
            (
                crate::ui::TrinaryChoice::TRINARY_CHOICE_MIDDLE,
                TrinaryChoice::Middle,
            ),
            (
                crate::ui::TrinaryChoice::TRINARY_CHOICE_RIGHT,
                TrinaryChoice::Right,
            ),
        ];
        for (input, expected) in cases {
            assert!(to_hal_trinary_choice(input) == expected);
        }
    }
}
