//! Local settings for suggestions and corrections. Nothing runs until the user opts in.
use serde::{Deserialize, Serialize};

choice!(TypingAccept { Tab, Right, RightAlt });
choice!(TypingEffect { Glow, Stroke, Watercolor, Echo, Off });

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typing {
    pub enabled: bool,
    pub typos: bool,
    pub commas: bool,
    pub grammar: bool,
    pub layout: bool,
    pub mixed_layout: bool,
    pub spaces: bool,
    pub second_look: bool,
    pub capitals: bool,
    pub phrases: bool,
    pub suggestions: bool,
    pub confirm: bool,
    pub learn: bool,
    pub undo: bool,
    pub backspace_undo: bool,
    pub on_enter: bool,
    pub eco: bool,
    pub ctrl_switch: bool,
    pub sensitivity: u8,
    pub delay_ms: u16,
    pub opacity: u8,
    pub accept: TypingAccept,
    pub effect: TypingEffect,
    pub dictionary: Vec<String>,
    /// Lowercase executable names, never paths.
    pub excluded: Vec<String>,
}

impl Default for Typing {
    fn default() -> Self {
        Self {
            enabled: false,
            typos: true,
            commas: true,
            grammar: true,
            layout: true,
            mixed_layout: true,
            spaces: true,
            second_look: true,
            capitals: true,
            phrases: true,
            suggestions: true,
            confirm: false,
            learn: false,
            undo: true,
            backspace_undo: false,
            on_enter: true,
            eco: false,
            ctrl_switch: false,
            sensitivity: 50,
            delay_ms: 50,
            opacity: 92,
            accept: TypingAccept::default(),
            effect: TypingEffect::default(),
            dictionary: Vec::new(),
            excluded: Vec::new(),
        }
    }
}

impl Typing {
    pub const MAX_WORDS: usize = 1000;

    fn word(input: &str) -> Option<&str> {
        let word = input.trim();
        let letter = |c: char| c.is_ascii_alphabetic() || matches!(c, 'А'..='я' | 'ё' | 'Ё');
        (word.chars().count() <= 48 && word.split(['-', '\'', '’']).all(|s| !s.is_empty() && s.chars().all(letter))).then_some(word)
    }

    pub fn add_word(&mut self, input: &str) -> bool {
        let Some(word) = Self::word(input) else {
            return false;
        };
        let lower = word.to_lowercase();
        if self.dictionary.len() >= Self::MAX_WORDS || self.dictionary.iter().any(|w| w.to_lowercase() == lower) {
            return false;
        }
        self.dictionary.push(word.to_string());
        true
    }

    fn executable(input: &str) -> Option<String> {
        // Paste an app name or the path copied by Explorer. Keep just the executable.
        let mut name = input.trim().trim_matches('"').rsplit(['/', '\\']).next()?.trim().to_lowercase();
        if name.is_empty() || name.ends_with('.') || name.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c)) {
            return None;
        }
        if !name.ends_with(".exe") {
            name.push_str(".exe");
        }
        (name != ".exe" && name.encode_utf16().count() <= 255).then_some(name)
    }

    pub fn add_exclusion(&mut self, input: &str) -> bool {
        let Some(name) = Self::executable(input) else {
            return false;
        };
        if self.excluded.contains(&name) {
            return false;
        }
        self.excluded.push(name);
        true
    }

    pub(super) fn normalize_lists(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.dictionary = self.dictionary.iter().filter_map(|s| Self::word(s)).filter(|s| seen.insert(s.to_lowercase())).take(Self::MAX_WORDS).map(String::from).collect();
        seen.clear();
        self.excluded = self.excluded.iter().filter_map(|s| Self::executable(s)).filter(|s| seen.insert(s.clone())).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn russian_rules_are_independent_and_do_not_enable_typing() {
        let previous = Config::parse("[typing]\nenabled = false\ntypos = false");
        assert!(!previous.typing.enabled && !previous.typing.typos);
        assert!(previous.typing.commas && previous.typing.grammar);
        for (commas, grammar) in [(true, false), (false, true), (false, false)] {
            let cfg = Config::parse(&format!("[typing]\nenabled = true\ncommas = {commas}\ngrammar = {grammar}"));
            assert!(cfg.typing.enabled && cfg.typing.typos);
            assert_eq!((cfg.typing.commas, cfg.typing.grammar), (commas, grammar));
            assert_eq!(Config::parse(&toml::to_string_pretty(&cfg).unwrap()), cfg);
        }
    }

    #[test]
    fn old_profiles_stay_opted_out_and_new_ones_round_trip() {
        let old = Config::parse("[general]\nupdates = false");
        assert!(!old.general.updates);
        assert_eq!(old.typing, Typing::default());
        assert!(!old.typing.enabled && !old.typing.learn);
        let mut c = Config::parse("[typing]\nenabled = true\neffect = 'unknown'\naccept = 'right-alt'\nopacity = 5\ndelay_ms = 1\nsensitivity = 150\nexcluded = ['CHAT.EXE']");
        assert!(c.typing.enabled);
        assert_eq!(c.typing.effect, TypingEffect::Glow);
        assert_eq!(c.typing.accept, TypingAccept::RightAlt);
        assert_eq!(c.typing.opacity, 30);
        assert_eq!((c.typing.delay_ms, c.typing.sensitivity), (5, 100));
        assert_eq!(c.typing.excluded, ["chat.exe"]);
        assert!(c.typing.add_word("  Опал  "));
        assert!(!c.typing.add_word("ОПАЛ"));
        assert!(!c.typing.add_word("two words"));
        assert!(c.typing.add_word("don't"));
        assert!(c.typing.add_word("сине-зелёный"));
        assert!(!c.typing.add_word(&"A".repeat(49)));
        assert!(c.typing.add_exclusion(r#""C:\My Apps\MY TOOL.EXE""#));
        assert!(!c.typing.add_exclusion("my tool"));
        assert!(!c.typing.add_exclusion("*.exe"));
        assert_eq!(c.typing.excluded, ["chat.exe", "my tool.exe"]);
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
    }
}
