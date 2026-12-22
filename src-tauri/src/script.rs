//! Scripts: Markdown where paragraphs are spoken lines, `_{…}_` is an edit
//! cue anchored where it sits, `[CHECK: …]` (or `_[CHECK: …]_`) is a note for
//! the author, `---` and `## Heading` start sections, `**bold**` is emphasis,
//! and an italic paragraph at the top is a preamble that isn't spoken.
//!
//! The parser only finds things; it never guesses what a cue means (that's
//! the agent's job) and never rewrites the source. Everything it finds keeps
//! its place in the source, as byte offsets for Rust and UTF-16 offsets for
//! the editor, so a script is saved back out exactly as it was written.

use serde::Serialize;

/// A stretch of the source: bytes `start..end`, and the same stretch in
/// UTF-16 code units (`from..to`), which is how the editor counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub from: usize,
    pub to: usize,
}

impl Span {
    fn bytes(start: usize, end: usize) -> Span {
        Span { start, end, from: 0, to: 0 }
    }
}

/// Some text and where it came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Text {
    pub text: String,
    pub span: Span,
}

/// A spoken word, as written (punctuation included).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Word {
    pub text: String,
    pub span: Span,
    pub section: usize,
    /// Inside `**…**`.
    pub emphasis: bool,
}

/// An edit cue, `_{…}_`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cue {
    /// Counts from 1, in script order.
    pub number: usize,
    /// What's inside the braces, trimmed.
    pub text: String,
    /// The whole cue, markers included.
    pub span: Span,
    pub section: usize,
    /// The spoken word just before the cue, if any: the cue happens after it.
    pub after_word: Option<usize>,
    /// The spoken word just after the cue, if any.
    pub before_word: Option<usize>,
}

/// Which of the cues with the same text cue `i` is, from 0: with its text,
/// how a classification finds it again after cues are added before it.
pub fn occurrence(cues: &[Cue], i: usize) -> usize {
    cues[..i].iter().filter(|c| c.text == cues[i].text).count()
}

/// A note for the author, `[CHECK: …]`: never spoken, never shown in a cut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub text: String,
    pub span: Span,
    pub section: usize,
    pub after_word: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Section {
    /// `None` for the part before the first heading, or after a `---` with
    /// no heading.
    pub heading: Option<Text>,
    /// From its heading (or first line) to its last line.
    pub span: Span,
    /// Its spoken words: indices into [`Script::words`].
    pub words: std::ops::Range<usize>,
}

/// Something in the source that looks like a mistake, such as a cue that is
/// never closed. The text is treated as spoken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub message: String,
    pub span: Span,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Script {
    /// A `# Title` before anything else.
    pub title: Option<Text>,
    /// An italic paragraph at the top, before anything spoken.
    pub preamble: Option<Text>,
    pub sections: Vec<Section>,
    pub words: Vec<Word>,
    pub cues: Vec<Cue>,
    pub notes: Vec<Note>,
    pub warnings: Vec<Warning>,
}

pub fn parse(source: &str) -> Script {
    let mut p = Parser { src: source, script: Script::default(), pending_break: false };
    for (start, end) in blocks(source) {
        p.block(start, end);
    }
    let mut script = p.script;
    for (i, cue) in script.cues.iter_mut().enumerate() {
        cue.number = i + 1;
    }
    fill_utf16(source, &mut script);
    script
}

/// The script's paragraphs: runs of lines with no blank line between them,
/// as byte ranges without the final line break.
fn blocks(src: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0;
    let mut at = 0;
    for line in src.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim();
        if trimmed.is_empty() {
            if let Some(s) = start.take() {
                out.push((s, end));
            }
        } else if is_heading_line(trimmed) || is_rule(trimmed) {
            // A heading or a rule is a block of its own, even with text on
            // the lines right before or after it, as in Markdown.
            if let Some(s) = start.take() {
                out.push((s, end));
            }
            out.push((at, at + body.len()));
        } else {
            start.get_or_insert(at);
            end = at + body.len();
        }
        at += line.len();
    }
    if let Some(s) = start {
        out.push((s, end));
    }
    out
}

/// `# Title`, `## Heading` and so on.
fn is_heading_line(line: &str) -> bool {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && line[hashes..].starts_with(' ')
}

struct Parser<'a> {
    src: &'a str,
    script: Script,
    /// A `---` was seen and no section has started since.
    pending_break: bool,
}

impl Parser<'_> {
    fn block(&mut self, start: usize, end: usize) {
        let raw = &self.src[start..end];
        let lead = raw.len() - raw.trim_start().len();
        let text = raw.trim();
        let (start, end) = (start + lead, start + lead + text.len());
        let hashes = text.bytes().take_while(|&b| b == b'#').count();
        let heading = hashes > 0 && text[hashes..].starts_with(' ') && !text.contains('\n');
        let nothing_yet = self.script.sections.is_empty() && self.script.preamble.is_none();

        if heading && hashes == 1 && self.script.title.is_none() && nothing_yet {
            self.script.title = Some(self.text_at(start + 2, end));
        } else if heading {
            let body = &text[hashes..];
            let skip = hashes + (body.len() - body.trim_start().len());
            let heading = self.text_at(start + skip, end);
            self.start_section(Some(heading), start, end);
        } else if is_rule(text) {
            self.pending_break = true;
        } else if nothing_yet && is_italic_paragraph(text) {
            self.script.preamble = Some(self.text_at(start + 1, end - 1));
        } else {
            if self.pending_break || self.script.sections.is_empty() {
                self.start_section(None, start, end);
            }
            self.paragraph(start, end);
            if let Some(section) = self.script.sections.last_mut() {
                section.span.end = end;
            }
        }
    }

    fn text_at(&self, start: usize, end: usize) -> Text {
        let raw = &self.src[start..end];
        let lead = raw.len() - raw.trim_start().len();
        let text = raw.trim();
        Text { text: text.to_string(), span: Span::bytes(start + lead, start + lead + text.len()) }
    }

    fn start_section(&mut self, heading: Option<Text>, start: usize, end: usize) {
        self.pending_break = false;
        let at = self.script.words.len();
        self.script.sections.push(Section { heading, span: Span::bytes(start, end), words: at..at });
    }

    fn section(&self) -> usize {
        self.script.sections.len() - 1
    }

    fn last_word(&self) -> Option<usize> {
        self.script.words.len().checked_sub(1)
    }

    /// Spoken text with cues, notes and emphasis in it.
    fn paragraph(&mut self, start: usize, end: usize) {
        let src = self.src;
        let mut i = start;
        let mut spoken = start;
        let mut emphasis = false;
        while i < end {
            let rest = &src[i..end];
            let markup = if rest.starts_with("_{") {
                Some(("_{", "}_", Kind::Cue))
            } else if rest.starts_with("_[CHECK:") {
                Some(("_[CHECK:", "]_", Kind::Note))
            } else if rest.starts_with("[CHECK:") {
                Some(("[CHECK:", "]", Kind::Note))
            } else if rest.starts_with("**") {
                Some(("**", "", Kind::Emphasis))
            } else {
                None
            };
            let Some((open, close, kind)) = markup else {
                i += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            };
            self.words(spoken, i, emphasis);
            if let Kind::Emphasis = kind {
                emphasis = !emphasis;
                i += 2;
                spoken = i;
                continue;
            }
            let inner = i + open.len();
            let Some(found) = src[inner..end].find(close) else {
                let what = if let Kind::Cue = kind { "cue" } else { "note" };
                self.script.warnings.push(Warning {
                    message: format!("this {what} is never closed with `{close}`"),
                    span: Span::bytes(i, inner),
                });
                // Spoken, as written.
                spoken = i;
                i = inner;
                continue;
            };
            let after = inner + found + close.len();
            let text = src[inner..inner + found].trim().to_string();
            let span = Span::bytes(i, after);
            let (section, after_word) = (self.section(), self.last_word());
            match kind {
                Kind::Cue => self.script.cues.push(Cue {
                    number: 0,
                    text,
                    span,
                    section,
                    after_word,
                    // Filled in by the next word spoken.
                    before_word: None,
                }),
                Kind::Note => self.script.notes.push(Note { text, span, section, after_word }),
                Kind::Emphasis => unreachable!(),
            }
            i = after;
            spoken = after;
        }
        self.words(spoken, end, emphasis);
    }

    /// The words in spoken text `start..end`. Runs of punctuation on their
    /// own (a comma after a cue) aren't words.
    fn words(&mut self, start: usize, end: usize, emphasis: bool) {
        let mut at = start;
        for piece in self.src[start..end].split(char::is_whitespace) {
            let (s, e) = (at, at + piece.len());
            at = e + self.src[e..].chars().next().map_or(0, char::len_utf8);
            if !piece.chars().any(char::is_alphanumeric) {
                continue;
            }
            let index = self.script.words.len();
            for cue in self.script.cues.iter_mut().rev() {
                if cue.before_word.is_some() || cue.after_word.is_some_and(|w| w >= index) {
                    break;
                }
                cue.before_word = Some(index);
            }
            self.script.words.push(Word { text: piece.to_string(), span: Span::bytes(s, e), section: self.section(), emphasis });
            if let Some(section) = self.script.sections.last_mut() {
                section.words.end = index + 1;
            }
        }
    }
}

enum Kind {
    Cue,
    Note,
    Emphasis,
}

/// `---`, `***` or `___` (a thematic break).
fn is_rule(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && ['-', '*', '_'].iter().any(|&m| compact.chars().all(|c| c == m))
}

/// A whole paragraph in `_…_` or `*…*`, and not a cue or note.
fn is_italic_paragraph(text: &str) -> bool {
    let wrapped = |m: char| text.len() > 2 && text.starts_with(m) && text.ends_with(m);
    let markup = text.starts_with("_{") || text.starts_with("_[CHECK:") || text.starts_with("**");
    !markup && (wrapped('_') || wrapped('*'))
}

/// Sets the UTF-16 offsets of every span from its byte offsets.
fn fill_utf16(src: &str, script: &mut Script) {
    // UTF-16 offset of every char boundary, by byte offset.
    let mut table = vec![0usize; src.len() + 1];
    let mut units = 0;
    for (b, c) in src.char_indices() {
        table[b] = units;
        units += c.len_utf16();
    }
    table[src.len()] = units;
    let fix = |s: &mut Span| {
        s.from = table[s.start];
        s.to = table[s.end];
    };
    let Script { title, preamble, sections, words, cues, notes, warnings } = script;
    for t in title.iter_mut().chain(preamble.iter_mut()) {
        fix(&mut t.span);
    }
    for s in sections {
        fix(&mut s.span);
        if let Some(h) = &mut s.heading {
            fix(&mut h.span);
        }
    }
    words.iter_mut().for_each(|w| fix(&mut w.span));
    cues.iter_mut().for_each(|c| fix(&mut c.span));
    notes.iter_mut().for_each(|n| fix(&mut n.span));
    warnings.iter_mut().for_each(|w| fix(&mut w.span));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made up, with every piece of syntax the format has.
    const SAMPLE: &str = "# Field Notes Launch

_Record in one go, then retakes. Keep it under four minutes._

I finally replaced the old notebook. _{holding the notebook up}_ It lasted **nine** years.

_{beat, then text on screen, also spoken}_ If you only want the link, it's below. _{link card for a few seconds}_

---

## The first version

_{screen recording of the first site}_

I built it over a weekend _{text on screen: \"a long weekend\"}_, and friends signed up. [CHECK: was it really a weekend?]

---

## Ending

That's all. _[CHECK: add a thank-you]_ See you soon.

_{end card with the link}_
";

    fn words(s: &Script) -> Vec<&str> {
        s.words.iter().map(|w| w.text.as_str()).collect()
    }

    #[test]
    fn finds_the_title_preamble_and_sections() {
        let s = parse(SAMPLE);
        assert_eq!(s.title.as_ref().unwrap().text, "Field Notes Launch");
        assert_eq!(s.preamble.as_ref().unwrap().text, "Record in one go, then retakes. Keep it under four minutes.");
        let headings: Vec<_> = s.sections.iter().map(|x| x.heading.as_ref().map(|h| h.text.as_str())).collect();
        assert_eq!(headings, [None, Some("The first version"), Some("Ending")]);
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    }

    #[test]
    fn headings_and_rules_need_no_blank_lines_around_them() {
        let s = parse("Opening line.\n## Middle\nMiddle line.\n---\nLast line.");
        let headings: Vec<_> = s.sections.iter().map(|x| x.heading.as_ref().map(|h| h.text.as_str())).collect();
        assert_eq!(headings, [None, Some("Middle"), None]);
        assert_eq!(words(&s), ["Opening", "line.", "Middle", "line.", "Last", "line."]);
        assert_eq!(s.sections.iter().map(|x| x.words.clone()).collect::<Vec<_>>(), [0..2, 2..4, 4..6]);
    }

    #[test]
    fn spoken_words_leave_out_cues_notes_and_markup() {
        let s = parse(SAMPLE);
        let w = words(&s);
        assert_eq!(&w[..12], ["I", "finally", "replaced", "the", "old", "notebook.", "It", "lasted", "nine", "years.", "If", "you"]);
        assert!(!w.iter().any(|w| w.contains('{') || w.contains("CHECK") || w.contains('*')));
        let nine = s.words.iter().find(|w| w.text == "nine").unwrap();
        assert!(nine.emphasis);
        assert!(!s.words[0].emphasis);
        // The comma after a cue isn't a word, and "weekend" keeps no comma.
        assert!(w.contains(&"weekend") && !w.contains(&","));
        assert_eq!(&SAMPLE[nine.span.start..nine.span.end], "nine");
    }

    #[test]
    fn cues_are_numbered_and_anchored_between_words() {
        let s = parse(SAMPLE);
        let texts: Vec<_> = s.cues.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "holding the notebook up",
                "beat, then text on screen, also spoken",
                "link card for a few seconds",
                "screen recording of the first site",
                "text on screen: \"a long weekend\"",
                "end card with the link",
            ]
        );
        assert_eq!(s.cues.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
        let word = |i: Option<usize>| i.map(|i| s.words[i].text.as_str());

        // Mid-paragraph: between the words around it.
        assert_eq!((word(s.cues[0].after_word), word(s.cues[0].before_word)), (Some("notebook."), Some("It")));
        // At a paragraph's start: before its first word.
        assert_eq!((word(s.cues[1].after_word), word(s.cues[1].before_word)), (Some("years."), Some("If")));
        // Two cues in a row before the same word.
        assert_eq!(word(s.cues[2].before_word), Some("I"));
        assert_eq!(word(s.cues[3].before_word), Some("I"));
        assert_eq!(s.cues[3].section, 1);
        assert_eq!((word(s.cues[4].after_word), word(s.cues[4].before_word)), (Some("weekend"), Some("and")));
        // The last cue: nothing spoken after it.
        assert_eq!((word(s.cues[5].after_word), s.cues[5].before_word), (Some("soon."), None));
    }

    #[test]
    fn notes_in_both_spellings() {
        let s = parse(SAMPLE);
        let notes: Vec<_> = s.notes.iter().map(|n| (n.text.as_str(), n.section)).collect();
        assert_eq!(notes, [("was it really a weekend?", 1), ("add a thank-you", 2)]);
        assert_eq!(&SAMPLE[s.notes[1].span.start..s.notes[1].span.end], "_[CHECK: add a thank-you]_");
        assert_eq!(s.words[s.notes[1].after_word.unwrap()].text, "all.");
    }

    #[test]
    fn spans_point_at_the_source() {
        let s = parse(SAMPLE);
        for c in &s.cues {
            let raw = &SAMPLE[c.span.start..c.span.end];
            assert!(raw.starts_with("_{") && raw.ends_with("}_") && raw.contains(&c.text), "{raw}");
        }
        for w in &s.words {
            assert_eq!(&SAMPLE[w.span.start..w.span.end], w.text);
        }
        let ending = &s.sections[2];
        assert_eq!(&SAMPLE[ending.span.start..ending.span.end], &SAMPLE[SAMPLE.find("## Ending").unwrap()..SAMPLE.len() - 1]);
        assert_eq!(words(&s)[ending.words.clone()], ["That's", "all.", "See", "you", "soon."]);
    }

    #[test]
    fn utf16_offsets_count_as_the_editor_does() {
        let src = "Ahmedabad — 🙂 café _{zoom in}_ done";
        let s = parse(src);
        let cue = &s.cues[0];
        let utf16: Vec<u16> = src.encode_utf16().collect();
        assert_eq!(String::from_utf16(&utf16[cue.span.from..cue.span.to]).unwrap(), "_{zoom in}_");
        let cafe = s.words.iter().find(|w| w.text == "café").unwrap();
        assert_eq!(String::from_utf16(&utf16[cafe.span.from..cafe.span.to]).unwrap(), "café");
        // "—" and "🙂" have no letters, so they aren't words.
        assert_eq!(words(&s), ["Ahmedabad", "café", "done"]);
    }

    #[test]
    fn a_cue_left_open_is_a_warning_and_read_as_spoken() {
        let s = parse("Hello _{no end here and more words");
        assert_eq!(s.cues.len(), 0);
        assert_eq!(s.warnings.len(), 1);
        assert_eq!(words(&s), ["Hello", "_{no", "end", "here", "and", "more", "words"]);
        assert_eq!(&"Hello _{no"[s.warnings[0].span.start..s.warnings[0].span.end], "_{");
    }

    #[test]
    fn sections_without_headings_and_multi_line_paragraphs() {
        let s = parse("One line\nand the next.\n\n---\n\nAfter a break.\r\n\r\n## Named\n\nLast.");
        assert_eq!(s.sections.len(), 3);
        assert_eq!(s.sections[1].heading, None);
        assert_eq!(words(&s)[s.sections[0].words.clone()], ["One", "line", "and", "the", "next."]);
        assert_eq!(s.title, None);
        assert_eq!(s.preamble, None);
    }

    #[test]
    fn an_italic_paragraph_later_on_is_spoken() {
        let s = parse("Spoken first.\n\n_said with a wink_");
        assert_eq!(s.preamble, None);
        assert_eq!(words(&s), ["Spoken", "first.", "_said", "with", "a", "wink_"]);
    }

    #[test]
    fn empty_scripts_parse() {
        assert_eq!(parse(""), Script::default());
        assert_eq!(parse("\n\n  \n").sections.len(), 0);
    }

    /// The real launch script, from the local mockup when it's there:
    /// `cargo test --lib script -- --ignored`.
    #[test]
    #[ignore = "reads the launch script from the local mockup"]
    fn the_launch_script() {
        let mockup = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/mockups/index.html"))
            .expect("docs/mockups/index.html");
        let start = mockup.find("const SCRIPT = `").expect("the script") + "const SCRIPT = `".len();
        let source = &mockup[start..start + mockup[start..].find("`;").unwrap()];
        let s = parse(source);
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert_eq!(s.cues.len(), 13);
        assert_eq!(s.notes.len(), 2);
        let headings: Vec<_> = s.sections.iter().map(|x| x.heading.as_ref().map(|h| h.text.as_str())).collect();
        assert_eq!(headings, [None, Some("Libredex"), Some("Leaflogue"), Some("Ending")]);
        for c in &s.cues {
            assert!(source[c.span.start..c.span.end].starts_with("_{"));
        }
        // The cue after "skills" sits before the comma, and anchors after it.
        let classic = s.cues.iter().find(|c| c.text.contains("The classic")).unwrap();
        assert_eq!(s.words[classic.after_word.unwrap()].text, "skills");
    }
}
