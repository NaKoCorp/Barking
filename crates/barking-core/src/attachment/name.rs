//! A file's name, cleaned before it is sent or shown (plan partie F,
//! "one name rule"). The app runs the same steps (`FileName.clean`), on the
//! same test vectors.

use unicode_segmentation::UnicodeSegmentation;

use crate::content::MAX_FILE_NAME_LEN;

/// Longest extension kept whole when a long name is cut, in bytes.
const MAX_EXTENSION_LEN: usize = 16;

/// `raw` as a name to send or show, or `None` when nothing is left:
/// 1. every White_Space character becomes a space;
/// 2. the other C0/C1 controls and the bidi, invisible and filler
///    characters are removed (U+200D ZWJ and U+FE0F stay, for emoji
///    sequences); `/` and `\` become `_`: a name never reads as a path
///    (a received name not clean already is refused, `check_attachment`);
/// 3. runs of spaces become one, the ends are trimmed;
/// 4. an empty result, `.` or `..` gives `None`;
/// 5. over [`MAX_FILE_NAME_LEN`] bytes, the name is cut on a grapheme
///    boundary: only its base when it has an extension (after the last
///    `.`, not the first character, 1 to 16 bytes long), else the whole;
/// 6. after a cut, trailing spaces are trimmed again.
///
/// Steps 1 to 3 work per scalar, never per grapheme. The result is at most
/// [`MAX_FILE_NAME_LEN`] bytes, and cleaning it again changes nothing.
#[must_use]
pub fn clean_file_name(raw: &str) -> Option<String> {
    let mut name = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_whitespace() {
            if !name.is_empty() && !name.ends_with(' ') {
                name.push(' ');
            }
        } else if c == '/' || c == '\\' {
            name.push('_');
        } else if !is_removed(c) {
            name.push(c);
        }
    }
    let trimmed = name.trim_end_matches(' ').len();
    name.truncate(trimmed);
    if name.len() > MAX_FILE_NAME_LEN {
        name = cut(&name);
    }
    (!name.is_empty() && name != "." && name != "..").then_some(name)
}

/// Step 2: a control (other than White_Space, handled first), a bidi or
/// invisible format character, or a filler that shows as nothing (Hangul
/// fillers, braille blank, variation selectors but U+FE0F, tags, musical
/// formatting, U+FFFC...): each could hide a real extension behind a blank
/// run (`facture<fillers>.pdf.exe`). The app's `FileName` lists the same.
fn is_removed(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'
                | '\u{200C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0E}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFC}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Steps 5 and 6 on a cleaned `name` over [`MAX_FILE_NAME_LEN`] bytes.
fn cut(name: &str) -> String {
    let extension = name
        .rfind('.')
        .filter(|&dot| dot > 0 && (1..=MAX_EXTENSION_LEN).contains(&(name.len() - dot - 1)));
    match extension {
        Some(dot) => {
            let (base, ext) = name.split_at(dot);
            let mut out = prefix(base, MAX_FILE_NAME_LEN - ext.len()).to_owned();
            out.push_str(ext);
            out
        }
        None => prefix(name, MAX_FILE_NAME_LEN).to_owned(),
    }
}

/// The longest prefix of `s` of whole graphemes within `max` bytes, its
/// trailing spaces trimmed.
fn prefix(s: &str, max: usize) -> &str {
    let end = s
        .grapheme_indices(true)
        .map(|(i, g)| i + g.len())
        .take_while(|&end| end <= max)
        .last()
        .unwrap_or(0);
    s[..end].trim_end_matches(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared vectors (the app's `FileNameTests` runs the same table).
    #[test]
    fn clean_vectors() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let vectors: Vec<(String, Option<String>)> = vec![
            ("rapport final.pdf".into(), Some("rapport final.pdf".into())),
            ("a\nb.txt".into(), Some("a b.txt".into())),
            ("a\tb  \r\n c.txt".into(), Some("a b c.txt".into())),
            (
                "invoice\u{202E}fdp.exe".into(),
                Some("invoicefdp.exe".into()),
            ),
            ("\u{2066}x\u{2069}.pdf".into(), Some("x.pdf".into())),
            (
                "a\u{200B}b\u{FEFF}c\u{00AD}.txt".into(),
                Some("abc.txt".into()),
            ),
            ("  \u{202E}\u{2066} ".into(), None),
            (String::new(), None),
            ("\u{7}bell\u{85}.txt".into(), Some("bell .txt".into())),
            (
                "\u{E9}".repeat(200) + ".pdf",
                Some("\u{E9}".repeat(125) + ".pdf"),
            ),
            ("a".repeat(300), Some("a".repeat(255))),
            (family.repeat(30) + ".png", Some(family.repeat(13) + ".png")),
            (
                "a".repeat(250) + ".abcdefghijklmnopq",
                Some(("a".repeat(250) + ".abcdefghijklmnopq")[..255].to_owned()),
            ),
            (".bashrc".into(), Some(".bashrc".into())),
            ("a \u{301}b.txt".into(), Some("a \u{301}b.txt".into())),
            ("a\u{200C}b.txt".into(), Some("ab.txt".into())),
            ("\r\n x.txt".into(), Some("x.txt".into())),
            ("a".repeat(254) + " b", Some("a".repeat(254))),
            (
                "a".repeat(250) + " bcdef.pdf",
                Some("a".repeat(250) + ".pdf"),
            ),
            // Fillers that show as nothing hide no extension any more.
            (
                "facture\u{3164}\u{3164}\u{3164}.pdf.exe".into(),
                Some("facture.pdf.exe".into()),
            ),
            (
                "photo\u{2800}\u{2800}.jpg\u{FFA0}.scr".into(),
                Some("photo.jpg.scr".into()),
            ),
            (
                "a\u{E0041}\u{E0042}\u{E007F}b\u{E0100}.txt".into(),
                Some("ab.txt".into()),
            ),
            (
                "x\u{034F}\u{115F}\u{1160}\u{17B4}\u{17B5}y.txt".into(),
                Some("xy.txt".into()),
            ),
            ("\u{1D173}\u{1BCA0}\u{FFFC}".into(), None),
            // Emoji presentation stays, the other variation selectors go.
            (
                "\u{2764}\u{FE0F}\u{FE00}.png".into(),
                Some("\u{2764}\u{FE0F}.png".into()),
            ),
            // Never a path.
            ("../../etc/passwd".into(), Some(".._.._etc_passwd".into())),
            ("a\\b/c.txt".into(), Some("a_b_c.txt".into())),
            (".".into(), None),
            ("..".into(), None),
            (" .. ".into(), None),
            ("\u{200B}.\u{200B}".into(), None),
            ("...".into(), Some("...".into())),
        ];
        for (raw, want) in &vectors {
            let got = clean_file_name(raw);
            assert_eq!(&got, want, "{raw:?}");
            if let Some(name) = &got {
                assert!(name.len() <= MAX_FILE_NAME_LEN, "{raw:?}");
                assert_eq!(clean_file_name(name).as_ref(), Some(name), "{raw:?}");
            }
        }
        // The byte counts the plan gives, keyed by row: a row added or
        // moved above never shifts them.
        let bytes_of = |raw: &str| {
            vectors
                .iter()
                .find(|(r, _)| r == raw)
                .and_then(|(_, want)| want.as_ref())
                .map(String::len)
        };
        assert_eq!(bytes_of(&("\u{E9}".repeat(200) + ".pdf")), Some(254));
        assert_eq!(bytes_of(&(family.repeat(30) + ".png")), Some(238));
        assert_eq!(bytes_of(&("a".repeat(250) + " bcdef.pdf")), Some(254));
    }

    /// Each listed character goes, ZWJ stays, and a cut never splits a
    /// grapheme: a base of one long grapheme cluster is dropped whole.
    #[test]
    fn removed_set_and_grapheme_cut() {
        for c in [
            '\u{0}',
            '\u{1F}',
            '\u{7F}',
            '\u{9F}',
            '\u{AD}',
            '\u{61C}',
            '\u{180E}',
            '\u{200B}',
            '\u{200C}',
            '\u{200E}',
            '\u{200F}',
            '\u{202A}',
            '\u{202E}',
            '\u{2060}',
            '\u{2064}',
            '\u{2066}',
            '\u{206F}',
            '\u{FEFF}',
            '\u{FFF9}',
            '\u{FFFB}',
            '\u{34F}',
            '\u{115F}',
            '\u{1160}',
            '\u{17B4}',
            '\u{17B5}',
            '\u{180B}',
            '\u{180C}',
            '\u{180D}',
            '\u{180F}',
            '\u{2800}',
            '\u{3164}',
            '\u{FE00}',
            '\u{FE0E}',
            '\u{FFA0}',
            '\u{FFFC}',
            '\u{1BCA0}',
            '\u{1BCA3}',
            '\u{1D173}',
            '\u{1D17A}',
            '\u{E0000}',
            '\u{E0001}',
            '\u{E007F}',
            '\u{E0100}',
            '\u{E0FFF}',
        ] {
            assert_eq!(
                clean_file_name(&format!("a{c}b")).as_deref(),
                Some("ab"),
                "{c:?}"
            );
        }
        for c in ['\u{2028}', '\u{2029}', '\u{A0}', '\u{3000}'] {
            assert_eq!(
                clean_file_name(&format!("a{c}b")).as_deref(),
                Some("a b"),
                "{c:?}"
            );
        }
        assert_eq!(clean_file_name("a\u{200D}b").as_deref(), Some("a\u{200D}b"));
        assert_eq!(clean_file_name("a\u{FE0F}b").as_deref(), Some("a\u{FE0F}b"));
        // Just outside the ranges: kept.
        for c in [
            '\u{17B6}',
            '\u{180A}',
            '\u{1BCA4}',
            '\u{1D172}',
            '\u{1D17B}',
        ] {
            let raw = format!("a{c}b");
            assert_eq!(
                clean_file_name(&raw).as_deref(),
                Some(raw.as_str()),
                "{c:?}"
            );
        }
        // One grapheme of 1 + 2 × 200 bytes: nothing fits but the extension.
        let long = format!("e{}.pdf", "\u{301}".repeat(200));
        assert_eq!(clean_file_name(&long).as_deref(), Some(".pdf"));
        // Without an extension, nothing is left.
        let long = format!("e{}", "\u{301}".repeat(200));
        assert_eq!(clean_file_name(&long), None);
    }
}
