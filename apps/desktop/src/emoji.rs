//! Emoji data for the picker (Unicode 15.0, drawn with the bundled Twemoji font).

use std::collections::HashMap;
use std::sync::OnceLock;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub group: &'static str,
    pub emoji: &'static str,
    pub name: &'static str,
}

/// Picker categories in display order, with a representative emoji.
pub const GROUPS: [(&str, &str); 9] = [
    ("smileys", "😀"),
    ("people", "👋"),
    ("nature", "🐻"),
    ("food", "🍔"),
    ("activities", "⚽"),
    ("travel", "🚗"),
    ("objects", "💡"),
    ("symbols", "❤️"),
    ("flags", "🏁"),
];

pub fn all() -> &'static [Emoji] {
    static LIST: OnceLock<Vec<Emoji>> = OnceLock::new();
    LIST.get_or_init(|| {
        include_str!("../assets/emoji.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut parts = l.splitn(3, '\t');
                Some(Emoji { group: parts.next()?, emoji: parts.next()?, name: parts.next()? })
            })
            .collect()
    })
}

// The picker is limited to the bundled font. Pasted emoji and messages from
// other clients can use any Unicode version supported by the lookup table.
#[derive(Default)]
struct Codes {
    names: HashMap<&'static str, String>,
    glyphs: HashMap<String, &'static str>,
}

fn codes() -> &'static Codes {
    static CODES: OnceLock<Codes> = OnceLock::new();
    CODES.get_or_init(|| {
        let mut codes = Codes::default();
        for emoji in emojis::iter() {
            for alias in emoji.shortcodes() {
                codes.glyphs.insert(alias.to_ascii_lowercase(), emoji.as_str());
            }
        }
        for base in emojis::iter() {
            let variants = base.skin_tones().into_iter().flatten().skip(1);
            for emoji in std::iter::once(base).chain(variants) {
                let glyph = emoji.as_str();
                let preferred = match glyph {
                    "👍" => Some("thumbsup"),
                    "👎" => Some("thumbsdown"),
                    "💩" => Some("poop"),
                    "🤣" => Some("rofl"),
                    "🙂" => Some("slight_smile"),
                    "🙁" => Some("slight_frown"),
                    _ => emoji.shortcode(),
                };
                let mut name = match (flag_code(glyph), preferred) {
                    (Some(code), _) => code,
                    (_, Some(code)) => code.to_ascii_lowercase(),
                    _ => emoji
                        .name()
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("_")
                        .to_ascii_lowercase(),
                };
                if codes.glyphs.get(&name).is_some_and(|&other| other != glyph) {
                    name.push_str("_emoji");
                }
                codes.glyphs.insert(name.clone(), glyph);
                codes.names.insert(glyph, name);
            }
        }
        for (alias, glyph) in [("scream_cat", "🙀"), ("party_popper", "🎉"), ("facepalm", "🤦"), ("shrug", "🤷")]
        {
            codes.glyphs.insert(alias.into(), glyph);
        }
        codes
    })
}

/// Discord spells country flags as `:flag_de:`. Keep the library aliases too.
fn flag_code(glyph: &str) -> Option<String> {
    let mut chars = glyph.chars();
    let (Some(a @ '🇦'..='🇿'), Some(b @ '🇦'..='🇿'), None) = (chars.next(), chars.next(), chars.next())
    else {
        return None;
    };
    let letter = |ch| (b'a' + (ch as u32 - '🇦' as u32) as u8) as char;
    Some(format!("flag_{}{}", letter(a), letter(b)))
}

/// Canonical, typable name, including for minimally qualified input like ❤.
pub fn shortcode(glyph: &str) -> Option<&'static str> {
    let emoji = emojis::get(glyph)?;
    codes().names.get(emoji.as_str()).map(String::as_str)
}

pub fn label(glyph: &str) -> String {
    shortcode(glyph).map(|name| format!(":{name}:")).unwrap_or_else(|| glyph.to_owned())
}

/// The byte offset is from the text renderer. A joined family, a flag or
/// a modified hand may span several glyph clusters in a fallback font.
pub fn hovered_code(text: &str, offset: usize) -> Option<&'static str> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    let mut cursor = unicode_segmentation::GraphemeCursor::new(offset, text.len(), true);
    let start = if cursor.is_boundary(text, 0).ok()? { offset } else { cursor.prev_boundary(text, 0).ok()?? };
    shortcode(text.get(start..)?.graphemes(true).next()?)
}

fn code_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')
}

fn in_link(s: &str) -> bool {
    let word = s.rsplit(char::is_whitespace).next().unwrap_or_default();
    word.contains("https://") || word.contains("http://")
}

/// Replace complete codes without changing URLs, times, unknown codes or
/// backtick-quoted examples. Keep adjacent codes independent.
pub fn expand(text: &str) -> String {
    if !text.contains(':') {
        return text.to_owned();
    }
    crate::markdown::map_text(text, expand_plain)
}
fn expand_plain(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut from = 0;
    let mut quoted = false;
    let mut link = false;
    for (i, ch) in text.char_indices() {
        if i < from {
            continue;
        }
        if ch == '`' {
            quoted = !quoted;
        }
        if ch.is_whitespace() {
            link = false;
        }
        if ch != ':' || quoted || link {
            continue;
        }
        if text[i..].starts_with("://") {
            link = true;
            continue;
        }
        let tail = &text[i + 1..];
        let Some(end) = tail.find(|c| !code_char(c)) else { break };
        if end == 0 || !tail[end..].starts_with(':') {
            continue;
        }
        if let Some(glyph) = codes().glyphs.get(&tail[..end].to_ascii_lowercase()) {
            result.push_str(&text[from..i]);
            result.push_str(glyph);
            from = i + end + 2;
        }
    }
    result.push_str(&text[from..]);
    result
}

/// The open code at the end of a draft, alongside @ and # completion.
pub fn query(draft: &str) -> Option<(&str, usize)> {
    let (prefix, typed) = draft.rsplit_once(':')?;
    if typed.len() < 2
        || !typed.chars().all(code_char)
        || in_link(prefix)
        || prefix.ends_with(|c: char| c.is_alphanumeric())
        || prefix.matches('`').count() % 2 == 1
    {
        return None;
    }
    Some((typed, prefix.len()))
}

/// Match both Unicode names and shortcodes, with exact codes before prefixes.
pub fn search(query: &str) -> Vec<Emoji> {
    let q = query.trim().trim_matches(':').to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let exact = codes().glyphs.get(&q).copied();
    let mut hits = Vec::new();
    for &entry in all() {
        let name = shortcode(entry.emoji).unwrap_or_default();
        let rank = if exact == Some(entry.emoji) {
            0
        } else if name.starts_with(&q)
            || emojis::get(entry.emoji).is_some_and(|e| e.shortcodes().any(|a| a.starts_with(&q)))
        {
            1
        } else if q.split_whitespace().all(|w| entry.name.contains(w) || name.contains(w)) {
            2
        } else {
            continue;
        };
        hits.push((rank, entry));
    }
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, entry)| entry).collect()
}

pub fn in_group(group: &str) -> impl Iterator<Item = Emoji> + '_ {
    all().iter().filter(move |e| e.group == group).copied()
}

/// Quick reactions offered first (like Discord's frequently used).
pub const QUICK: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🎉", "🔥", "👀"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_loads_and_searches() {
        assert!(all().len() > 1500);
        assert!(GROUPS.iter().all(|(g, _)| in_group(g).next().is_some()));
        let hits = search("thumbs up");
        assert!(hits.iter().any(|e| e.emoji == "👍"), "{hits:?}");
        assert!(search("   ").is_empty());
        assert_eq!(search(":smile:")[0].emoji, "😄");
        assert_eq!(search("+1")[0].emoji, "👍");
        assert_eq!(search("heART")[0].emoji, "❤️");
    }

    #[test]
    fn picker_and_quick_reactions_have_typable_names() {
        for glyph in all().iter().map(|e| e.emoji).chain(QUICK).chain(GROUPS.map(|(_, glyph)| glyph)) {
            let name = shortcode(glyph).unwrap_or_else(|| panic!("missing shortcode for {glyph}"));
            assert!(!name.is_empty() && name.chars().all(code_char), "{name}");
            assert_eq!(expand(&label(glyph)), glyph, "{name}");
        }
    }

    #[test]
    fn expands_adjacent_and_pasted_codes_preserving_literals() {
        assert_eq!(expand("Grüße :SMILE::heart:!\n:+1: :thumbsup:"), "Grüße 😄❤️!\n👍 👍");
        let unchanged = "12:30:45 :unknown: `:smile:` https://example.org/:heart: :unfinished";
        assert_eq!(expand(unchanged), unchanged);
        assert_eq!(expand("https://example.org/:heart: :smile:"), "https://example.org/:heart: 😄");
        assert_eq!(query("😄:smi"), Some(("smi", 4)));
        for text in [":", ":s", ":smile:", "12:34", "https://a.org/:sm", "`:smi", "word:sm"] {
            assert_eq!(query(text), None, "{text}");
        }
    }

    #[test]
    fn hover_resolves_whole_graphemes_and_variants() {
        for glyph in ["👨‍👩‍👧‍👦", "👍🏽", "🇩🇪", "❤️", "1️⃣", "👩‍💻"] {
            let text = format!("hi {glyph}😄");
            let code = shortcode(glyph).unwrap();
            for (offset, _) in glyph.char_indices() {
                assert_eq!(hovered_code(&text, 3 + offset), Some(code), "{glyph} byte {offset}");
            }
            assert_eq!(hovered_code(&text, 3 + glyph.len()), Some("smile"));
            assert_eq!(expand(&format!(":{code}:")), glyph);
        }
        assert_eq!(label("❤"), ":heart:");
        assert_eq!(label("🇩🇪"), ":flag_de:");
        assert_eq!(expand(":flag_de: :de:"), "🇩🇪 🇩🇪");
        assert_eq!(hovered_code("😄", 1), None);
        assert_eq!(hovered_code("text", 0), None);
    }
}
