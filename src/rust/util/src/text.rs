// SPDX-License-Identifier: Apache-2.0

// Host text acceptance must stay independent of the fonts installed on a product.
pub fn allowed_char(c: char) -> bool {
    matches!(
        c,
        ' '..='~'
            | '\u{00a1}' // ¡
            | '\u{00a7}' // §
            | '\u{00aa}'..='\u{00ab}' // ª«
            | '\u{00b0}' // °
            | '\u{00ba}'..='\u{00bb}' // º»
            | '\u{00bf}'..='\u{00c2}' // ¿ÀÁÂ
            | '\u{00c4}' // Ä
            | '\u{00c6}'..='\u{00cf}' // ÆÇÈÉÊËÌÍÎÏ
            | '\u{00d1}'..='\u{00d4}' // ÑÒÓÔ
            | '\u{00d6}' // Ö
            | '\u{00d9}'..='\u{00dc}' // ÙÚÛÜ
            | '\u{00df}'..='\u{00e2}' // ßàáâ
            | '\u{00e4}' // ä
            | '\u{00e6}'..='\u{00ef}' // æçèéêëìíîï
            | '\u{00f1}'..='\u{00f4}' // ñòóô
            | '\u{00f6}' // ö
            | '\u{00f9}'..='\u{00fc}' // ùúûü
            | '\u{00ff}' // ÿ
            | '\u{0152}'..='\u{0153}' // Œœ
            | '\u{0178}' // Ÿ
            | '\u{2013}'..='\u{2014}' // –—
            | '\u{201a}' // ‚
            | '\u{201e}' // „
            | '\u{2026}' // …
            | '\u{2039}'..='\u{203a}' // ‹›
            | '\u{20ac}' // €
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_allowed_char() {
        let additional = "¡§ª«°º»¿ÀÁÂÄÆÇÈÉÊËÌÍÎÏÑÒÓÔÖÙÚÛÜßàáâäæçèéêëìíîïñòóôöùúûüÿŒœŸ–—‚„…‹›€";
        for c in '\0'..=char::MAX {
            let expected = (' '..='~').contains(&c) || additional.contains(c);
            assert_eq!(allowed_char(c), expected, "{c:?}");
        }
        assert_eq!(95 + additional.chars().count(), 162);
    }
}
