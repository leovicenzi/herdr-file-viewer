//! Per-block spoken language for documents mixing English and Portuguese.
//!
//! A block is judged by its words: each word is evidence for the language that uses it more
//! (from a frequency table of both, `assets/speech-lang-freq.tsv`), and a Portuguese accent is
//! strong evidence. Letter-pattern detection (whatlang) misreads short technical English as
//! Portuguese ("Part 1: Vocabularies freeze a past consensus"), so it only breaks ties, and only
//! when it is sure. A block without clear evidence inherits from its neighbours (a heading from
//! the block it introduces, anything else from the block before it). Code is read in English.
//! Language never changes within a block.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;
use whatlang::{Detector, Lang};

use super::chunking::SpeechChunk;

/// Below this many words whatlang is not consulted at all.
const MIN_DETECT_WORDS: usize = 6;
/// Summed word evidence a block needs to settle its own language (positive = English).
const DECIDE: f32 = 2.0;
/// One word can weigh at most this much, so a single rare word doesn't outvote a sentence.
const WORD_CAP: f32 = 3.0;
/// What an accented letter English doesn't use (ã, ç, é…) counts for at least.
const ACCENT: f32 = 2.0;

/// `word -> (English, Portuguese)` frequency on the Zipf scale; see scripts/gen-lang-freq.py.
fn frequencies() -> &'static HashMap<&'static str, (f32, f32)> {
    static TABLE: OnceLock<HashMap<&'static str, (f32, f32)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        include_str!("../../assets/speech-lang-freq.tsv")
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\t');
                let word = f.next()?;
                let en = f.next()?.parse().ok()?;
                let pt = f.next()?.parse().ok()?;
                Some((word, (en, pt)))
            })
            .collect()
    })
}

fn has_portuguese_accent(word: &str) -> bool {
    word.chars().any(|c| "ãõçáéíóúâêôà".contains(c))
}

/// Summed evidence that `text` is English (positive) or Portuguese (negative). Links are left
/// out: the words of an address ("downloads", "meeting") say nothing about the prose around it.
fn evidence(text: &str) -> f32 {
    let table = frequencies();
    text.split_whitespace()
        .filter(|token| !token.contains("://") && !token.starts_with("www."))
        .flat_map(|token| token.split(|c: char| !(c.is_alphabetic() || c == '\'')))
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| {
            let score = table
                .get(w.as_str())
                .map_or(0.0, |&(en, pt)| (en - pt).clamp(-WORD_CAP, WORD_CAP));
            if has_portuguese_accent(&w) {
                score.min(-ACCENT)
            } else {
                score
            }
        })
        .sum()
}

fn decide(evidence: f32) -> Option<SpeechLang> {
    if evidence >= DECIDE {
        Some(SpeechLang::En)
    } else if evidence <= -DECIDE {
        Some(SpeechLang::Pt)
    } else {
        None
    }
}
/// Bound the document-wide sample, which only sets the default for undecided blocks.
const DOCUMENT_SAMPLE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechLang {
    #[default]
    En,
    Pt,
}

impl SpeechLang {
    pub fn label(self) -> &'static str {
        match self {
            SpeechLang::En => "EN",
            SpeechLang::Pt => "PT",
        }
    }
}

/// What a block is, as far as language inheritance cares. Local-only, never serialized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockKind {
    #[default]
    Prose,
    Heading,
    Code,
}

fn detector() -> Detector {
    Detector::with_allowlist(vec![Lang::Eng, Lang::Por])
}

fn from_whatlang(lang: Lang) -> SpeechLang {
    match lang {
        Lang::Por => SpeechLang::Pt,
        _ => SpeechLang::En,
    }
}

/// whatlang's answer, only when it is sure of it.
fn reliable_detection(text: &str) -> Option<SpeechLang> {
    let words = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphabetic))
        .count();
    if words < MIN_DETECT_WORDS {
        return None;
    }
    detector()
        .detect(text)
        .filter(whatlang::Info::is_reliable)
        .map(|info| from_whatlang(info.lang()))
}

/// The block's own language, or `None` when its words don't settle it.
pub fn classify(text: &str) -> Option<SpeechLang> {
    decide(evidence(text)).or_else(|| reliable_detection(text))
}

/// Assign `lang` to every chunk. Chunks of one block are contiguous and share `block`.
pub fn assign(chunks: &mut [SpeechChunk]) {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        match blocks.last_mut() {
            Some((start, end)) if chunks[*start].block == chunk.block => *end = i + 1,
            _ => blocks.push((i, i + 1)),
        }
    }
    let text = |(start, end): (usize, usize)| -> String {
        chunks[start..end]
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let kinds: Vec<BlockKind> = blocks.iter().map(|&(s, _)| chunks[s].kind).collect();
    let own: Vec<Option<SpeechLang>> = blocks
        .iter()
        .zip(&kinds)
        .map(|(&b, kind)| match kind {
            BlockKind::Code => Some(SpeechLang::En),
            _ => classify(&text(b)),
        })
        .collect();

    let mut sample = String::new();
    for (&b, kind) in blocks.iter().zip(&kinds) {
        if *kind != BlockKind::Code && sample.len() < DOCUMENT_SAMPLE_BYTES {
            sample.push_str(&text(b));
            sample.push(' ');
        }
    }
    let document = classify(&sample).unwrap_or(SpeechLang::En);

    // Code is English but must not drag the surrounding prose's language with it.
    let prose = |i: usize| kinds[i] != BlockKind::Code;
    let mut resolved = vec![document; blocks.len()];
    let mut previous = None;
    for i in 0..blocks.len() {
        resolved[i] = match own[i] {
            Some(lang) => lang,
            None => {
                let next = (i + 1..blocks.len()).find(|&j| prose(j) && own[j].is_some());
                let next = next.and_then(|j| own[j]);
                if kinds[i] == BlockKind::Heading {
                    next.or(previous).unwrap_or(document)
                } else {
                    previous.or(next).unwrap_or(document)
                }
            }
        };
        if prose(i) {
            previous = Some(resolved[i]);
        }
    }
    for (&(start, end), lang) in blocks.iter().zip(resolved) {
        for chunk in &mut chunks[start..end] {
            chunk.lang = lang;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_decide_english_and_portuguese() {
        // Letter patterns read these as Portuguese; their words are plainly English.
        assert_eq!(
            classify("Part 1: Vocabularies freeze a past consensus"),
            Some(SpeechLang::En)
        );
        assert_eq!(
            classify("Part 2: Mapping between vocabularies loses meaning"),
            Some(SpeechLang::En)
        );
        assert_eq!(classify("Run the tests"), Some(SpeechLang::En));
        assert_eq!(
            classify("To install the plugin, run the command below and restart herdr."),
            Some(SpeechLang::En)
        );
        assert_eq!(
            classify("Para instalar o plugin, rode o comando abaixo e reinicie o herdr."),
            Some(SpeechLang::Pt)
        );
        // Portuguese full of English terms stays Portuguese.
        assert_eq!(
            classify("Fiz o deploy do branch novo e abri um pull request com o feedback do review."),
            Some(SpeechLang::Pt)
        );
        assert_eq!(classify("Pressione t para ler"), Some(SpeechLang::Pt));
        assert_eq!(
            classify("Fontes que consultei: https://fcds.med.miami.edu/downloads/annual-meetings/rules"),
            Some(SpeechLang::Pt),
            "a link's words are not evidence"
        );
        assert_eq!(classify("Instalação"), Some(SpeechLang::Pt));
        assert_eq!(classify("Próximo passo"), Some(SpeechLang::Pt));
    }

    #[test]
    fn too_little_evidence_decides_nothing() {
        assert_eq!(classify("Ok."), None);
        assert_eq!(classify("Plugin"), None);
        assert_eq!(classify("herdr 1.18.0"), None);
    }
}
