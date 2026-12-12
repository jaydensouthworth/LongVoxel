//! Shared single-line text editing for prompts, properties, paths and files.
//! The system clipboard is opened lazily on an explicit copy, cut or paste.
//! Keep it alive across document switches so we keep owning the X11 selection.
use anyhow::{ensure, Context, Result};
use arboard::Clipboard;
use std::{cell::RefCell, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use winit::keyboard::{KeyCode, ModifiersState as Mods};

thread_local! {
    static CLIPBOARD: RefCell<Option<Clipboard>> = const { RefCell::new(None) };
}

fn clipboard<T>(use_it: impl FnOnce(&mut Clipboard) -> Result<T>) -> Result<T> {
    CLIPBOARD.with_borrow_mut(|c| {
        if c.is_none() {
            *c = Some(Clipboard::new().context("Clipboard unavailable")?);
        }
        use_it(c.as_mut().unwrap())
    })
}

pub(super) fn copy_text(value:String)->Result<()>{
    clipboard(|cb|cb.set_text(value).context("Cannot copy to clipboard"))
}

#[derive(Default)]
pub(super) struct Line {
    pub text: String,
    pub cursor: usize,
    anchor: Option<usize>,
}

impl Line {
    pub fn new(text: String, selected: bool) -> Self {
        Self {
            cursor: text.len(),
            text,
            anchor: selected.then_some(0),
        }
    }

    pub fn selection(&self) -> Range<usize> {
        let a = self.anchor.unwrap_or(self.cursor);
        self.cursor.min(a)..self.cursor.max(a)
    }

    pub fn point(&mut self, pos: usize, extend: bool) {
        // Drop stale pointer hits when a key changed the field between paints.
        if !self.text.is_char_boundary(pos) {
            return;
        }
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    fn replace(&mut self, range: Range<usize>, value: &str) {
        self.cursor = range.start + value.len();
        self.text.replace_range(range, value);
        self.anchor = None;
    }

    fn paste(&mut self, text: &str) -> Result<()> {
        // Never dispatch pasted keys. A multiline paste remains one editable
        // value, including in the command line. Preserve ordinary path spaces.
        ensure!(text.len() <= 65536, "Paste at most 64 KiB into one field");
        let text = text
            .trim_end_matches(['\n', '\r'])
            .replace("\r\n", " ")
            .replace(['\n', '\r', '\t'], " ");
        ensure!(
            !text.chars().any(char::is_control),
            "Clipboard contains unprintable control characters"
        );
        if !text.is_empty() {
            self.replace(self.selection(), &text);
        }
        Ok(())
    }

    // Treat separators as boundaries even between letters in a path
    // (e.g. gate.material.ron) or a component field (Light.color).
    fn word_part(s: &str) -> bool {
        s.chars().any(|c| c.is_alphanumeric() || c == '_')
    }

    fn left(&self, word: bool) -> usize {
        let prefix = &self.text[..self.cursor];
        if word {
            prefix
                .grapheme_indices(true)
                .rev()
                .skip_while(|(_, g)| !Self::word_part(g))
                .take_while(|(_, g)| Self::word_part(g))
                .last()
                .map_or(0, |(i, _)| i)
        } else {
            prefix
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }

    fn right(&self, word: bool) -> usize {
        let tail = &self.text[self.cursor..];
        if word {
            tail.grapheme_indices(true)
                .skip_while(|(_, g)| !Self::word_part(g))
                .take_while(|(_, g)| Self::word_part(g))
                .last()
                .map_or(self.text.len(), |(i, w)| self.cursor + i + w.len())
        } else {
            self.cursor + tail.graphemes(true).next().map_or(0, str::len)
        }
    }

    pub fn edit(&mut self, key: KeyCode, text: Option<&str>, mods: Mods) -> Result<()> {
        use KeyCode::*;
        let command = mods.control_key() || mods.super_key();
        let shift = mods.shift_key();
        let range = self.selection();
        match key {
            KeyA if command => self.select_all(),
            KeyC | KeyX if command => {
                if !range.is_empty() {
                    clipboard(|cb| {
                        cb.set_text(&self.text[range.clone()])
                            .context("Cannot copy selection")
                    })?;
                    if key == KeyX {
                        self.replace(range, "");
                    }
                }
            }
            KeyV if command => {
                let paste = clipboard(|cb| cb.get_text().context("No text on the clipboard"))?;
                self.paste(&paste)?;
            }
            Home => self.point(0, shift),
            End => self.point(self.text.len(), shift),
            ArrowLeft | ArrowRight => {
                let left = key == ArrowLeft;
                let to = if !shift && !range.is_empty() {
                    if left {
                        range.start
                    } else {
                        range.end
                    }
                } else if left {
                    self.left(command)
                } else {
                    self.right(command)
                };
                self.point(to, shift);
            }
            Backspace | Delete if !range.is_empty() => self.replace(range, ""),
            Backspace => self.replace(self.left(command)..self.cursor, ""),
            Delete => self.replace(self.cursor..self.right(command), ""),
            KeyU if command => self.replace(0..self.cursor, ""),
            KeyK if command => self.replace(self.cursor..self.text.len(), ""),
            KeyW if command => {
                let before = &self.text[..self.cursor];
                let i = before
                    .trim_end()
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
                self.replace(i..self.cursor, "");
            }
            _ if !command && !mods.alt_key() => {
                if let Some(t) = text.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                {
                    self.replace(range, t);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;
    #[test]
    fn words_and_combining_marks() -> Result<()> {
        let mut line = Line::new("gate.東 e\u{301}".into(), false);
        line.edit(Backspace, None, Mods::empty())?;
        assert_eq!(line.text, "gate.東 ");
        line.edit(ArrowLeft, None, Mods::CONTROL | Mods::SHIFT)?;
        assert_eq!(&line.text[line.selection()], "東 ");
        line.edit(KeyB, Some("brass"), Mods::empty())?;
        assert_eq!(line.text, "gate.brass");
        line.point(0, false);
        line.edit(ArrowRight, None, Mods::CONTROL | Mods::SHIFT)?;
        assert_eq!(&line.text[line.selection()], "gate");
        line.edit(Delete, None, Mods::empty())?;
        assert_eq!(line.text, ".brass");
        Ok(())
    }
    #[test]
    fn paste_is_literal_and_failed_edits_preserve_the_selection() -> Result<()> {
        let mut line = Line::new("anchor".into(), true);
        assert!(line.paste("☃\0").is_err());
        assert_eq!(&line.text[line.selection()], "anchor");
        line.paste("arch\r\n:q!\n")?;
        assert_eq!(line.text, "arch :q!");
        line.point(4, false);
        line.edit(KeyK, None, Mods::CONTROL)?;
        assert_eq!(line.text, "arch");
        line.edit(Home, None, Mods::SHIFT)?;
        line.paste("East Tower")?;
        assert_eq!(line.text, "East Tower");
        Ok(())
    }
}
