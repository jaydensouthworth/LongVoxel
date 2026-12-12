//! Shared scene and project search. Normalize the index once. Typing a
//! character only allocates for the query and growing result buffers.
use memchr::memmem::Finder;
use std::collections::HashMap;
#[derive(Debug)]
pub(super) struct Key {
    name: String,
    path: String,
}

impl Key {
    pub fn same_name(&self, other: &Self) -> bool {
        self.name == other.name
    }

    pub fn new(name: &str, path: &str) -> Self {
        Self {
            name: name.to_lowercase(),
            path: path.to_lowercase().replace('\\', "/"),
        }
    }
}

#[derive(Clone, Copy)]
enum Field {
    Any,
    Name,
    Kind,
    Path,
    Extension,
    State,
}

struct Term {
    exclude: bool,
    field: Field,
    text: Finder<'static>,
}

#[derive(Default)]
pub(super) struct Query {
    filters: Vec<Term>,
    terms: Vec<Term>,
}

impl Query {
    pub fn parse(input: &str) -> Self {
        Self::parse_with(input, |_, _| false)
    }

    /// The Project browser can claim metadata comparisons while retaining
    /// the gallery's quoting, escaping, negation and namespace behavior.
    pub fn parse_with(input: &str, mut claim: impl FnMut(&str, bool) -> bool) -> Self {
        let mut query = Self::default();
        let mut quoted = false;
        let mut token = String::new();
        for c in input.chars() {
            match c {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => {
                    query.push(&token, &mut claim);
                    token.clear();
                }
                _ => token.push(c),
            }
        }
        query.push(&token, &mut claim);
        query
    }

    fn push(&mut self, word: &str, claim: &mut impl FnMut(&str, bool) -> bool) {
        let lower = word.to_lowercase();
        let (word, exclude) = match lower.strip_prefix('-') {
            Some(text) if !text.is_empty() => (text, true),
            _ => (&lower[..], false),
        };
        if claim(word, exclude) {
            return;
        }
        let (field, text) = match word.split_once(':') {
            Some(("t" | "type", value)) => (Field::Kind, value),
            Some(("n" | "name", value)) => (Field::Name, value),
            Some(("in" | "path", value)) => (Field::Path, value),
            Some(("ext", value)) => (Field::Extension, value.trim_start_matches('.')),
            Some(("is", value)) => (Field::State, value),
            // A colon in an authored name like yard:wall is literal.
            _ => (Field::Any, word),
        };
        if !text.is_empty() {
            let dest = match field {
                Field::Kind | Field::State | Field::Extension => &mut self.filters,
                _ => &mut self.terms,
            };
            dest.push(Term {
                exclude,
                field,
                text: Finder::new(text.replace('\\', "/").as_bytes()).into_owned(),
            });
        }
    }

    fn accepts(&self, kinds: &str, states: &str, extension: Option<&str>) -> bool {
        self.filters.iter().all(|term| {
            let t = term.text.needle();
            let found = match term.field {
                Field::Kind => kinds.split_ascii_whitespace().any(|k| k.as_bytes() == t),
                Field::State => states.split_ascii_whitespace().any(|s| s.as_bytes() == t),
                Field::Extension => extension.is_some_and(|s| s.as_bytes() == t),
                _ => unreachable!(),
            };
            found != term.exclude
        })
    }

    /// Lower ranks come first. Keep the order supplied by the caller within
    /// each rank. Unqualified terms also match folders in the project view.
    fn score(&self, name: &str, path: &str, include_paths: bool) -> Option<usize> {
        let mut worst = 0;
        for term in &self.terms {
            let t = &term.text;
            let rank = match term.field {
                Field::Path => t.find(path.as_bytes()).map(|_| 0),
                Field::Any | Field::Name => match t.find(name.as_bytes()) {
                    Some(0) if name.len() == t.needle().len() => Some(0),
                    Some(0) => Some(1),
                    Some(i) if !name[..i].ends_with(char::is_alphanumeric) => Some(2),
                    Some(_) => Some(3),
                    None if include_paths && matches!(term.field, Field::Any) => {
                        t.find(path.as_bytes()).map(|_| 4)
                    }
                    None => None,
                },
                _ => unreachable!(),
            };
            if term.exclude == rank.is_some() {
                return None;
            }
            if let Some(rank) = rank {
                worst = worst.max(rank);
            }
        }
        Some(worst)
    }

    pub fn rank(&self, key: &Key, kinds: &str, states: &str, include_paths: bool) -> Option<usize> {
        if !self.filters.is_empty()
            && !self.accepts(kinds, states, key.path.rsplit_once('.').map(|(_, ext)| ext))
        {
            return None;
        }
        self.score(&key.name, &key.path, include_paths)
    }
}

// Keep text for consecutive hits in the same allocation. The authoring
// metadata (PathBuf, ownership, source links, etc.) stays cold while typing.
// Evaluate exact t:/is:/ext: filters once per distinct combination.
struct Span {
    start: usize,
    split: usize,
    end: usize,
    class: usize,
}

#[derive(Default)]
pub(super) struct Catalog {
    text: String,
    spans: Vec<Span>,
    classes: HashMap<(String, String, Option<String>), usize>,
}

impl Catalog {
    pub fn push(&mut self, key: Key, aliases: String, states: String) {
        let start = self.text.len();
        self.text.push_str(&key.name);
        let split = self.text.len();
        self.text.push_str(&key.path);
        let ext = key.path.rsplit_once('.').map(|(_, x)| x.to_owned());
        let next = self.classes.len();
        let class = *self.classes.entry((aliases, states, ext)).or_insert(next);
        self.spans.push(Span {
            start,
            split,
            end: self.text.len(),
            class,
        });
    }

    pub fn equal_names(&self, name: &str) -> std::ops::Range<usize> {
        let start = self
            .spans
            .partition_point(|s| &self.text[s.start..s.split] < name);
        let count = self.spans[start..].partition_point(|s| &self.text[s.start..s.split] == name);
        start..start + count
    }

    pub fn prepare<'a>(&'a self, query: &'a Query) -> impl Fn(usize) -> Option<usize> + 'a {
        let mut accepted = vec![true; self.classes.len()];
        if !query.filters.is_empty() {
            for ((aliases, states, ext), &i) in &self.classes {
                accepted[i] = query.accepts(aliases, states, ext.as_deref());
            }
        }
        move |row| {
            let s = &self.spans[row];
            if !accepted[s.class] {
                return None;
            }
            if query.terms.is_empty() {
                return Some(0);
            }
            query.score(
                &self.text[s.start..s.split],
                &self.text[s.split..s.end],
                true,
            )
        }
    }
}

/// Stable bucket order without sorting strings or moving the indexed data.
#[derive(Default)]
pub(super) struct Results {
    lower: [Vec<usize>; 4],
}

impl Results {
    pub fn collect(
        &mut self,
        output: &mut Vec<usize>,
        matches: impl Iterator<Item = (usize, usize)>,
    ) {
        output.clear();
        for (index, rank) in matches {
            if rank == 0 {
                output.push(index);
            } else {
                self.lower[rank - 1].push(index);
            }
        }
        for bucket in &mut self.lower {
            output.append(bucket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_handles_namespaces_paths_quotes_negation_and_extension() {
        let key = Key::new("Yard:Corner Rail", "Assets/Wood Kits/Set A.VOX");
        let find = |input| Query::parse(input).rank(&key, "model models voxel", "source", true);
        assert_eq!(
            find(r#"t:model "corner rail" path:"wood kits" -is:missing"#),
            Some(2)
        );
        assert_eq!(
            find(r#"name:yard:corner type:models ext:.VOX -steel"#),
            Some(1)
        );
        assert_eq!(find(r#""yard:corner rail" -t:mesh"#), Some(0));
        assert_eq!(find(r#"in:assets\wood rail"#), Some(2));
        assert_eq!(find(r#"yard:corner -path:"wood kits""#), None);
        assert_eq!(find("wood"), Some(4));
        assert_eq!(find("t:mesh"), None);
        assert_eq!(find("-is:source"), None);
        assert_eq!(find(r#""CORNER RA"#), Some(2));
        assert_eq!(find("ext:vo"), None);
        assert_eq!(Query::parse("wood").rank(&key, "model", "", false), None);
    }

    #[test]
    fn packed_text_matches_individual_ranking_including_accents_and_empty_paths() {
        let rows = [
            ("a", "houses/a.WAV", "sound", "linked source"),
            (
                "Blue_House",
                "village/town.scene.ron",
                "model voxel",
                "current",
            ),
            ("BŁĘKIT", "", "material", "current"),
            (
                "Éowyn/œ",
                "Models/arch.vox",
                "model voxel",
                "source unlinked",
            ),
        ];
        let mut c = Catalog::default();
        for (name, path, kind, state) in rows {
            c.push(Key::new(name, path), kind.into(), state.into());
        }
        for text in [
            "",
            "ęk",
            "-t:model houses",
            "œ",
            "n:é -is:current",
            "ext:wav",
            "t:voxel ext:vox -is:linked",
            "path:",
            "-in:town",
            "house",
            "name:e",
            "is:current",
        ] {
            let q = Query::parse(text);
            let score = c.prepare(&q);
            for (i, (name, path, kind, state)) in rows.into_iter().enumerate() {
                assert_eq!(
                    score(i),
                    q.rank(&Key::new(name, path), kind, state, true),
                    "{text} {name}"
                );
            }
        }
        assert_eq!(c.equal_names("błękit"), 2..3);
        assert!(c.equal_names("house").is_empty());
    }

    #[test]
    fn stable_results_and_clear_old_buckets() {
        let mut results = Results::default();
        let mut out = Vec::new();
        results.collect(&mut out, [4, 0, 1, 3, 2, 1, 4].into_iter().enumerate());
        assert_eq!(out, [1, 2, 5, 4, 3, 0, 6]);
        results.collect(&mut out, [2, 1].into_iter().enumerate());
        assert_eq!(out, [1, 0]);
    }
}
