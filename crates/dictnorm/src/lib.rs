//! The one comparison rule shared by the dictionary packs and the app.
//!
//! English headwords are WordNet's own lowercase spellings, but the language packs carry other
//! scripts verbatim, and Arabic lemmas are largely vocalized (`كِتاب`): a reader typing the plain
//! word must still find them. `tools/dictpack` writes a pack's `lemma_norm` with [`key`] and the
//! app normalizes what was typed with the same function, so both sides of the comparison are
//! built by one rule and cannot drift apart.
//!
//! Only what a reader types interchangeably is folded away: Arabic combining marks and tatweel
//! and the alef forms. Latin accents are kept (`élève` is not `eleve`), and `ة`/`ه`, `ى`/`ي`
//! stay distinct: they are different letters, and WordNet's lemmas keep them.

/// Combining marks that a reader leaves out when typing Arabic: harakat and the Quranic
/// annotation marks, plus tatweel, which is pure decoration.
fn is_stripped(ch: char) -> bool {
    matches!(
        ch,
        '\u{0610}'..='\u{061a}'
            | '\u{0640}'
            | '\u{064b}'..='\u{065f}'
            | '\u{0670}'
            | '\u{06d6}'..='\u{06dc}'
            | '\u{06df}'..='\u{06e4}'
            | '\u{06e7}'..='\u{06e8}'
            | '\u{06ea}'..='\u{06ed}'
    )
}

/// The alef a reader types when the source distinguishes them: bare alef stands for all of
/// these in ordinary writing.
fn fold(ch: char) -> char {
    match ch {
        '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0671}' => '\u{0627}',
        other => other,
    }
}

/// The key a word is compared by: lowercase, single spaces, Arabic marks and alef variants
/// folded. Empty for a word that is only marks or spaces.
pub fn key(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut space = false;
    for ch in word.chars() {
        if is_stripped(ch) {
            continue;
        }
        let ch = fold(ch);
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.extend(ch.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_and_spacing_collapse() {
        assert_eq!(key("  Ice   Cream "), "ice cream");
    }

    #[test]
    fn a_vocalized_arabic_lemma_matches_the_plain_word() {
        assert_eq!(key("كِتَاب"), "كتاب");
        assert_eq!(key("كِتاب"), key("كتاب"));
        // Tatweel is decoration, not a letter.
        assert_eq!(key("كــتاب"), "كتاب");
        // آ / أ / إ / ٱ are written with a bare alef.
        assert_eq!(key("أب"), "اب");
        assert_eq!(key("آب"), "اب");
        assert_eq!(key("إب"), "اب");
    }

    #[test]
    fn latin_accents_and_other_letters_are_kept() {
        assert_eq!(key("Élève"), "élève");
        // ة and ه are different letters; so are ى and ي.
        assert_eq!(key("مدرسة"), "مدرسة");
        assert_ne!(key("مدرسة"), key("مدرسه"));
    }
}
