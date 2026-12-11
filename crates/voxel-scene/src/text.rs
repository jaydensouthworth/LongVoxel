//! RON as text: what the writer and the messages need of a value without
//! reading it as anything.
//!
//! A row's fields are kept as the text they were written in (`file.rs`),
//! so that a kind this build has never heard of goes through it whole.
//! Two things are still asked of such text: to be written back in one
//! spelling whoever wrote it ([`canon`]), and to say where in it a field
//! stands ([`field_at`]), for a message that names a line. Both need no
//! more than its tokens.

/// One token of a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tok<'a> {
    /// `(`, `[` or `{`.
    Open(char),
    Close(char),
    Comma,
    Colon,
    /// Anything else, as written: a name, a number, a string with its
    /// quotes.
    Atom(&'a str),
}

/// The tokens of `text`, each with where it begins. Blanks and comments
/// are passed over. (Text that is no RON still comes apart into tokens:
/// whether it is a value is its reader's to say.)
pub(crate) fn tokens(text: &str) -> Vec<(usize, Tok<'_>)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            _ if c.is_ascii_whitespace() => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                // (a comment in a comment is one, in RON as in Rust)
                let mut depth = 0;
                while i < bytes.len() {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'(' | b'[' | b'{' => {
                out.push((i, Tok::Open(c as char)));
                i += 1;
            }
            b')' | b']' | b'}' => {
                out.push((i, Tok::Close(c as char)));
                i += 1;
            }
            b',' => {
                out.push((i, Tok::Comma));
                i += 1;
            }
            b':' => {
                out.push((i, Tok::Colon));
                i += 1;
            }
            _ => {
                let end = quoted(bytes, i).unwrap_or_else(|| {
                    let mut j = i;
                    while j < bytes.len() {
                        let b = bytes[j];
                        let comment = b == b'/' && matches!(bytes.get(j + 1), Some(b'/') | Some(b'*'));
                        if b.is_ascii_whitespace() || b"()[]{},:\"'".contains(&b) || comment {
                            break;
                        }
                        j += 1;
                    }
                    // (never nothing: a quote that opens no string is a token by itself)
                    j.max(i + 1)
                });
                out.push((i, Tok::Atom(&text[i..end])));
                i = end;
            }
        }
    }
    out
}

/// Where the string or the character that begins at `i` ends, if one
/// begins there: `"..."`, `'.'`, and those with `b` or `r##` before them.
fn quoted(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    if bytes.get(j) == Some(&b'b') {
        j += 1;
    }
    let mut hashes = None;
    if bytes.get(j) == Some(&b'r') {
        let mut k = j + 1;
        while bytes.get(k) == Some(&b'#') {
            k += 1;
        }
        if bytes.get(k) == Some(&b'"') {
            hashes = Some(k - j - 1);
            j = k;
        }
    }
    let quote = *bytes.get(j)?;
    if quote != b'"' && (quote != b'\'' || hashes.is_some()) {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        match (bytes[j], hashes) {
            // (as written between the quotes, to as many hashes as it began with)
            (b'"', Some(n)) if bytes[j + 1..].iter().take(n).filter(|&&b| b == b'#').count() == n => return Some(j + 1 + n),
            (b'\\', None) => j += 1,
            (b, None) if b == quote => return Some(j + 1),
            _ => {}
        }
        j += 1;
    }
    Some(bytes.len())
}

/// A value in the one spelling the writer uses: on one line, a blank
/// after each comma and each colon and nowhere else, no comma before a
/// closing bracket, no comments. What it says is not touched: a number is
/// left as it was written.
pub fn canon(text: &str) -> String {
    canon_with(text, |word| word)
}

/// As [`canon`], with each word of the value - a name, a number, a
/// string with its quotes: whatever is no bracket, comma or colon -
/// written as `spell` says.
pub(crate) fn canon_with<'a>(text: &'a str, spell: impl Fn(&'a str) -> &'a str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut comma, mut atom) = (false, false);
    for (_, tok) in tokens(text) {
        if let Tok::Close(c) = tok {
            // (a comma with nothing after it says nothing)
            comma = false;
            atom = false;
            out.push(c);
            continue;
        }
        if comma {
            out.push_str(", ");
            comma = false;
        }
        match tok {
            Tok::Open(c) => out.push(c),
            Tok::Close(_) => unreachable!(),
            Tok::Comma => comma = true,
            Tok::Colon => out.push_str(": "),
            Tok::Atom(a) => {
                // (two things with nothing between them are kept two)
                if atom {
                    out.push(' ');
                }
                out.push_str(spell(a));
            }
        }
        atom = matches!(tok, Tok::Atom(_));
    }
    out
}

/// Where in a row's text - `(name: value, ..)` - the field `name` is
/// written: the place of its name.
pub(crate) fn field_at(row: &str, name: &str) -> Option<usize> {
    let toks = tokens(row);
    let mut depth = 0;
    for (k, (at, tok)) in toks.iter().enumerate() {
        match tok {
            Tok::Open(_) => depth += 1,
            Tok::Close(_) => depth -= 1,
            Tok::Atom(a) if depth == 1 && *a == name && matches!(toks.get(k + 1), Some((_, Tok::Colon))) => return Some(*at),
            _ => {}
        }
    }
    None
}

/// The comments a file begins with, before anything it says: kept as
/// they are when the file is written again, where everything after them
/// is written anew.
pub(crate) fn heading(text: &str) -> &str {
    let begins = tokens(text).first().map_or(text.len(), |(at, _)| *at);
    text[..begins].trim_end()
}

/// Which line of `text` the byte at `at` is on, counted from one.
pub(crate) fn line_of(text: &str, at: usize) -> usize {
    1 + text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count()
}

/// How far two spellings are apart: the fewest letters put in, left out
/// or changed that make one of the other. (For "did you mean".)
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut last = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let here = row[j];
            row[j] = if a[i - 1] == b[j - 1] { last } else { 1 + last.min(row[j]).min(row[j - 1]) };
            last = here;
        }
    }
    row[b.len()]
}

/// The one of `known` nearest to `name` in spelling, if any is near.
pub(crate) fn nearest<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    known.map(|k| (distance(name, k), k)).filter(|(d, k)| *d <= 1 + name.len().min(k.len()) / 3).min().map(|(_, k)| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_written_in_one_spelling() {
        // blanks, line ends and comments go; what is said stays, to the digit
        assert_eq!(canon("( a:1.50 ,// how much\n at : ( 1.0, /* up */ 2.0,3.0 , ) , )"), "(a: 1.50, at: (1.0, 2.0, 3.0))");
        assert_eq!(canon("Some(((0.0, 0.0, 0.0), (1024.0, 1024.0, 1024.0)))"), "Some(((0.0, 0.0, 0.0), (1024.0, 1024.0, 1024.0)))");
        assert_eq!(canon("{ \"a, b\" : [ 1 , 2 ] , \"c\":() }"), "{\"a, b\": [1, 2], \"c\": ()}");
        // what is in a string is the string's
        assert_eq!(canon("( s : \"x , y // z\" , t:'\\'' , u: r#\"a \" b\"# )"), "(s: \"x , y // z\", t: '\\'', u: r#\"a \" b\"#)");
        assert_eq!(canon("\"an \\\"odd\\\" one\""), "\"an \\\"odd\\\" one\"");
        assert_eq!(canon("Named ( by : \"x\" )"), "Named(by: \"x\")");
        assert_eq!(canon(" -1e-5 "), "-1e-5");
        assert_eq!(canon("/* a /* nested */ one */ 7"), "7");
        // and once written so, it is written so again
        for text in ["(a: 1.50, at: (1.0, 2.0, 3.0))", "()", "Bounce(0.5)", "((1.0, 0.8, 0.4, 1.0), (1.0, 0.45, 0.1, 1.0))"] {
            assert_eq!(canon(text), text);
        }
        // what it writes reads as what was written
        let v: (f32, Vec<u8>, Option<String>) = ron::from_str(&canon("( 1.5 , [ 1,2 , ] , Some ( \"a b\" ) , )")).unwrap();
        assert_eq!(v, (1.5, vec![1, 2], Some("a b".into())));
    }

    #[test]
    fn a_field_is_found_where_it_is_written() {
        let row = "(a: (b: 1),\n  b: 2,\n  // c: 9\n  c: \"b: 3\")";
        assert_eq!(field_at(row, "b").map(|at| line_of(row, at)), Some(2));
        assert_eq!(field_at(row, "c").map(|at| line_of(row, at)), Some(4));
        assert_eq!(field_at(row, "d"), None);
        assert_eq!(heading("// one\n// two\n\n(format: 1)"), "// one\n// two");
        assert_eq!(heading("(format: 1)"), "");
        assert_eq!((distance("embers", "ember"), distance("smoke", "smoke"), distance("rain", "dust")), (1, 0, 4));
        assert_eq!(nearest("ember", ["embers", "sparks"].into_iter()), Some("embers"));
        assert_eq!(nearest("fog", ["embers", "sparks"].into_iter()), None);
    }
}
