//! Shared scene and project search. Normalize the index once. Typing a
//! character only allocates for the query and growing result buffers.
#[derive(Debug)]
pub(super) struct Key {
    name: String,
    path: String,
}

impl Key {
    pub fn name(&self) -> &str {
        &self.name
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
    text: String,
}

#[derive(Default)]
pub(super) struct Query(Vec<Term>);

impl Query {
    pub fn parse(input: &str) -> Self {
        let mut query = Self::default();
        let mut quoted = false;
        let mut token = String::new();
        for c in input.chars() {
            match c {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => {
                    query.push(&token);
                    token.clear();
                }
                _ => token.push(c),
            }
        }
        query.push(&token);
        query
    }

    fn push(&mut self, word: &str) {
        let lower = word.to_lowercase();
        let (word, exclude) = match lower.strip_prefix('-') {
            Some(text) if !text.is_empty() => (text, true),
            _ => (&lower[..], false),
        };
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
            self.0.push(Term {
                exclude,
                field,
                text: text.replace('\\', "/"),
            });
        }
    }

    /// Lower ranks come first. Keep the order supplied by the caller within
    /// each rank. Unqualified terms also match folders in the project view.
    pub fn rank(&self, key: &Key, kinds: &str, states: &str, include_paths: bool) -> Option<usize> {
        let mut worst = 0;
        for term in &self.0 {
            let t = term.text.as_str();
            let rank = match term.field {
                Field::Kind => kinds.split_ascii_whitespace().any(|k| k == t).then_some(0),
                Field::State => states.split_ascii_whitespace().any(|s| s == t).then_some(0),
                Field::Extension => key
                    .path
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext == t)
                    .then_some(0),
                Field::Path => key.path.contains(t).then_some(0),
                Field::Any | Field::Name => match key.name.find(t) {
                    Some(0) if key.name == t => Some(0),
                    Some(0) => Some(1),
                    Some(i) if !key.name[..i].ends_with(char::is_alphanumeric) => Some(2),
                    Some(_) => Some(3),
                    None if include_paths
                        && matches!(term.field, Field::Any)
                        && key.path.contains(t) =>
                    {
                        Some(4)
                    }
                    None => None,
                },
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
    fn stable_results_and_clear_old_buckets() {
        let mut results = Results::default();
        let mut out = Vec::new();
        results.collect(&mut out, [4, 0, 1, 3, 2, 1, 4].into_iter().enumerate());
        assert_eq!(out, [1, 2, 5, 4, 3, 0, 6]);
        results.collect(&mut out, [2, 1].into_iter().enumerate());
        assert_eq!(out, [1, 0]);
    }
}
