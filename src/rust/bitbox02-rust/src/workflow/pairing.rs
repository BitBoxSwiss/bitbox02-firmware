// SPDX-License-Identifier: Apache-2.0

use crate::hal::Ui;
use crate::hal::ui::{ConfirmKind, ConfirmParams, UserAbort};
use crate::i18n::I18n as _;

use alloc::string::String;

/// Format a pairing hash to a format that is easy for humans to visually compare.
pub fn format_hash(hash: &[u8; 32]) -> String {
    let mut encoded = [0u8; 60];
    let encoded = binascii::b32encode(&hash[..], &mut encoded).unwrap();
    // SAFETY: Base32 output contains only ASCII characters.
    let encoded = unsafe { core::str::from_utf8_unchecked(encoded) };
    format!(
        "{} {}\n{} {}",
        &encoded[0..5],
        &encoded[5..10],
        &encoded[10..15],
        &encoded[15..20]
    )
}

pub async fn confirm(hal: &mut impl crate::hal::Hal, hash: &[u8; 32]) -> Result<(), UserAbort> {
    let title = crate::tr!(hal, "Pairing code");
    let params = ConfirmParams {
        title: &title,
        body: &format_hash(hash),
        kind: ConfirmKind::PairingCode,
        ..Default::default()
    };

    hal.ui().confirm(&params).await
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;

    use alloc::boxed::Box;

    #[async_test::test]
    async fn test_confirm() {
        let mut mock_hal = TestingHal::new();

        assert!(confirm(
            &mut mock_hal,
            b"\x59\x28\x9b\xdb\xbb\xb6\xb6\x8e\x8f\x12\x7f\x49\xa5\x25\xb0\x30\x13\x50\x0b\x3c\x1a\xf2\x62\x6f\x40\x07\xeb\xe4\x4f\x09\xc8\x6b").await.is_ok());

        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "Pairing code".into(),
                body: "LEUJX W53W2\n3I5DY SP5E2".into(),
                longtouch: false,
            },]
        );
    }
}
