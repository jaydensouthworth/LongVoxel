//! A layer file, as read.
//!
//! A scene is a folder of these, weakest first. A layer says what it
//! defines (`defs`: rows keyed by kind and name; `entities`: rows keyed by
//! an id) and what it changes in the layers under it (`over`). The two
//! are written differently on purpose: a key defined twice is an error
//! that names both files, and a change whose target is not there is said
//! and dropped, never made into half a thing (`stack.rs`).
//!
//! Nothing here knows what a kind's fields mean. A row's body is kept as
//! [`Fields`]: one level of field names over RON text, which the kind's
//! own type reads when somebody asks (`kinds.rs`). So a kind this build
//! has never heard of is still read, kept and listed.
//!
//! Plain RON as ron 0.12.2 reads it, with no extensions: an Option is
//! written `Some(..)`.

use anyhow::{anyhow, ensure, Context as _, Result};
use ron::value::RawValue;
use serde::de::{DeserializeOwned, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use voxel_ecs::id::Id;

/// The one format there is so far.
pub const FORMAT: u32 = 1;

/// What a layer file is for. (`Defs`: kept by hand, comments and all; no
/// tool writes it - `write.rs` - and what is changed of its rows is laid
/// over them from another layer.)
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Scene,
    Layer,
    Defs,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Where it was read from - or, of a layer made by registered code,
    /// the file that asked for it and who made it: for messages, and for
    /// the paths it names, which are relative to its folder.
    #[serde(skip)]
    pub path: PathBuf,
    /// The comments its file begins with: the one thing of a file's
    /// wording that is kept when it is written again (`write.rs`).
    #[serde(skip)]
    pub heading: String,
    pub format: u32,
    pub name: String,
    pub role: Role,
    /// Packs whose registered code this layer names.
    #[serde(default)]
    pub needs: Vec<String>,
    /// The versions of the kinds its rows are written in, where not 1. A
    /// kind that has moved on since is read through its `migrate`
    /// (`registry.rs`), and the newest is what is written back.
    #[serde(default)]
    pub kinds: BTreeMap<String, u32>,
    /// Where it is, metres (the two corners): a layer that says so is a
    /// *place* - a settlement, one building site - and its rows are in
    /// the scene only while it is resident (`place.rs`). One that does
    /// not is always there.
    #[serde(default)]
    pub region: Option<([f64; 3], [f64; 3])>,
    /// How near its region whoever looks at the scene has to come for a
    /// place to be made resident, metres, where that is not what the one
    /// who asks takes for every place.
    #[serde(default)]
    pub reach: Option<f64>,
    /// The layers under this one, weakest first.
    #[serde(default)]
    pub layers: Vec<LayerRef>,
    /// Definitions: kind -> name -> fields, in the order written.
    #[serde(default)]
    pub defs: Table<Table<Fields>>,
    #[serde(default)]
    pub entities: Vec<Record>,
    #[serde(default)]
    pub over: Over,
    /// Not the engine's: kept as written for whoever asks for the key.
    #[serde(default)]
    pub extra: BTreeMap<String, Box<RawValue>>,
}

/// A layer under another: a file beside it, one built by registered
/// code when the scene is opened (`Registry::maker`), or every place in
/// a folder (each `*.layer.ron` in it, in the order of their names).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub enum LayerRef {
    File(PathBuf),
    /// In a template source, inherit the named definition from the
    /// current scene. Rebinding its file updates all derived templates.
    Template(String),
    Made {
        by: String,
        #[serde(deserialize_with = "trimmed")]
        with: Box<RawValue>,
    },
    Places(PathBuf),
}

/// A value kept as the text it was written in, less the blanks and
/// comments about it.
pub(crate) fn trimmed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Box<RawValue>, D::Error> {
    Ok(Box::<RawValue>::deserialize(d)?.trim_boxed())
}

/// An entity as a file has it: an id that is never reused, a name that
/// is only for people, and its parts by the name of their kind.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: IdText,
    /// A template instance owns the rows below `id/` in the composed stage.
    /// Only the instance and its overrides are written back to the scene.
    #[serde(default, deserialize_with = "template_name")]
    pub from: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub parent: Option<IdText>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub off: bool,
    #[serde(default)]
    pub parts: Table<Fields>,
}

fn template_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

/// What a layer changes in the layers under it.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Over {
    /// Definitions: only the fields changed.
    pub defs: Table<Table<Fields>>,
    /// Entities, by id.
    pub entities: Table<OverRec>,
    /// Definitions a weaker layer made, put out of use: kind -> names.
    pub hide: Table<Vec<String>>,
}

/// What is changed of one entity. A part named here that the entity has
/// not is added to it; one named in `without` is taken from it.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct OverRec {
    pub name: Option<String>,
    pub parent: Option<Option<IdText>>,
    pub off: Option<bool>,
    pub parts: Table<Fields>,
    pub without: Vec<String>,
}

/// An id as a file writes it, in one of three spellings:
/// - a label a person or an authoring function wrote (`storm.cloud`): its
///   own id on purpose, so that a file reads as what it says;
/// - `#` and thirteen characters, minted by a tool from 63 bits of chance
///   ([`IdText::mint`]), so that two people adding things on two branches
///   do not meet;
/// - `~` and a count, made by a running session.
///
/// Rows are kept and compared by this text. The number it is to a world
/// of entities ([`IdText::id`]) is made from it and never written.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct IdText(pub String);

impl std::fmt::Display for IdText {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The thirty-two characters a minted id is written in: the digits and
/// the capitals, less the three that are taken for digits (I, L, O) and
/// the one that spells words (U).
const MINTED: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn label_id(text: &str) -> u64 {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    (hash & !Id::SESSION).max(1)
}

impl IdText {
    /// The number this id is: what an entity of a world is found by
    /// (`voxel_ecs::id`). Of a minted id, its 63 bits; of a session's,
    /// its count with the bit that marks a session's; of a label, a hash
    /// of it. Never 0, which is no thing's, and never with the session's
    /// bit unless a session made it. (Two labels may hash to one number:
    /// that is looked for when a stack is composed, and is an error that
    /// names both.)
    pub fn id(&self) -> Result<Id> {
        let text = self.0.as_str();
        // A tool-minted instance can have named or minted descendants.
        // Keep the spelling and hash of every existing plain label. A
        // session's descendants remain in the session ID space.
        if text.starts_with(['#', '~']) {
            if let Some((root, rest)) = text.split_once('/') {
                let root = IdText(root.into()).id()?;
                ensure!(rest.split('/').all(|s| !s.is_empty()), "empty child ID in {text:?}");
                let label = label_id(text);
                return Ok(Id(label | if root.session() { Id::SESSION } else { 0 }));
            }
        }
        if let Some(code) = text.strip_prefix('#') {
            ensure!(code.len() == 13, "the id \"{text}\": one that begins with # is thirteen characters after it, as a tool mints them");
            let mut n = 0u128;
            for c in code.bytes() {
                let digit =
                    MINTED.iter().position(|&m| m == c).ok_or_else(|| anyhow!("the id \"{text}\": '{}' is not a character of a minted id", c as char))?;
                n = n << 5 | digit as u128;
            }
            ensure!(n != 0 && n < Id::SESSION as u128, "the id \"{text}\" is no 63 bits");
            Ok(Id(n as u64))
        } else if let Some(count) = text.strip_prefix('~') {
            let n: u64 = count.parse().map_err(|_| anyhow!("the id \"{text}\": one that begins with ~ is a session's count"))?;
            ensure!(n != 0 && n < Id::SESSION, "the id \"{text}\" is no session's count");
            Ok(Id(Id::SESSION | n))
        } else {
            ensure!(!text.is_empty(), "an id that is no text at all");
            Ok(Id(label_id(text)))
        }
    }

    /// The spelling of a number that was minted, or that a session made.
    /// (A label's number has no spelling: the label is what is written.)
    pub fn of(id: Id) -> IdText {
        if id.session() {
            return IdText(format!("~{}", id.0 & !Id::SESSION));
        }
        let mut text = String::from("#");
        for place in (0..13).rev() {
            text.push(MINTED[(id.0 >> (5 * place) & 31) as usize] as char);
        }
        IdText(text)
    }

    /// An id nothing has had: 63 bits of chance.
    pub fn mint() -> IdText {
        use std::hash::{BuildHasher, Hasher};
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // (the standard library's own source of chance - a hasher's keys,
        // which it draws from the system - over the clock and a count:
        // no crate is leaned on for it)
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        IdText::of(Id((h.finish() & !Id::SESSION).max(1)))
    }
}

/// A RON map, read in the order written. (Order is kept because order is
/// meant: the layers of a voxel stack are weakest first, and a table of
/// effects is the GPU table's order.) A key written twice is kept twice
/// here and is an error when the stack is composed, where the file can be
/// named.
#[derive(Clone, Debug, PartialEq)]
pub struct Table<T>(pub Vec<(String, T)>);

impl<T> Default for Table<T> {
    fn default() -> Self {
        Table(Vec::new())
    }
}

impl<T> Table<T> {
    pub fn get(&self, key: &str) -> Option<&T> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The row of this key, made (at the end) if it is not there.
    pub fn entry(&mut self, key: &str) -> &mut T
    where
        T: Default,
    {
        let at = match self.0.iter().position(|(k, _)| k == key) {
            Some(at) => at,
            None => {
                self.0.push((key.to_string(), T::default()));
                self.0.len() - 1
            }
        };
        &mut self.0[at].1
    }

    pub fn remove(&mut self, key: &str) -> Option<T> {
        let at = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(at).1)
    }

    /// Where the row of this key stands among the others.
    pub fn position(&self, key: &str) -> Option<usize> {
        self.0.iter().position(|(k, _)| k == key)
    }

    /// A row put in at a place (at the end, if there is no such place):
    /// what puts back one that was taken out.
    pub fn insert(&mut self, at: usize, key: &str, value: T) {
        self.0.insert(at.min(self.0.len()), (key.to_string(), value));
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Table<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rows<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Rows<T> {
            type Value = Table<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                // (not "struct ...": ron takes a map asked for in those
                // words for a flattened struct and reads its keys otherwise)
                f.write_str("a map of names to rows")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Table<T>, A::Error> {
                let mut rows = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    rows.push((key, map.next_value::<T>()?));
                }
                Ok(Table(rows))
            }
        }
        d.deserialize_map(Rows(std::marker::PhantomData))
    }
}

/// The body of a row: one level of field names over RON text.
///
/// Read by asking the deserializer for a struct and taking each key as a
/// string and each value as the text it was written in. That is serde's
/// public contract; that ron hands a struct to a visitor this way, with
/// no struct name and with `()` for none, is ron 0.12.2's, and the tests
/// below hold it. If it ever breaks, a splitter of one struct level takes
/// its place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields(pub Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Body;
        impl<'de> Visitor<'de> for Body {
            type Value = Fields;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("fields in parentheses: (name: value, ..)")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    // (as written, less the blanks and comments about it)
                    fields.push((key, map.next_value::<Box<RawValue>>()?.trim_boxed()));
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_struct("", &[], Body)
    }
}

impl Fields {
    /// A value's fields, every one of them, as its kind writes them and
    /// in the writer's spelling (`text::canon`).
    pub fn of<T: Serialize>(value: &T) -> Result<Fields> {
        let text = ron::to_string(value).map_err(|e| anyhow!("{e}"))?;
        let mut fields = ron::from_str::<Fields>(&text).map_err(|e| anyhow!("not a row of fields ({e}): {text}"))?;
        for (_, value) in &mut fields.0 {
            // (A variant that is called `None` - no turn, nothing a
            // particle meets - ron writes `r#None`, to keep it apart from
            // the `None` of an Option. A row is read as its kind's own
            // type, which asks for the enum where there is one, and
            // there the bare word is the variant: written bare, as a
            // person would write it.)
            *value = authored_value(value.get_ron())?;
        }
        Ok(fields)
    }

    /// These fields less the ones `weaker` says the same of: what is left
    /// to say over it. (Of a value's fields against those of its kind's
    /// default: the row as a file writes it, defaults left out.)
    pub fn without(&self, weaker: &Fields) -> Fields {
        let same = |name: &str, value: &RawValue| {
            weaker.get(name).is_some_and(|w| crate::text::canon(w.get_ron()) == crate::text::canon(value.get_ron()))
        };
        Fields(self.0.iter().filter(|(name, value)| !same(name, value)).cloned().collect())
    }

    /// One field taken away: where among the others it stood, and what
    /// it said.
    pub fn remove(&mut self, name: &str) -> Option<(usize, Box<RawValue>)> {
        let at = self.0.iter().position(|(k, _)| k == name)?;
        Some((at, self.0.remove(at).1))
    }

    /// These fields as a `T`: one left out has `T`'s default, one `T` has
    /// not is an error.
    pub fn to<T: DeserializeOwned>(&self) -> Result<T> {
        let owned;
        let text = if self.0.is_empty() { "()" } else {
            owned = self.text();
            &owned
        };
        ron::from_str::<T>(text).map_err(|e| anyhow!("{} in {text}", e.code))
    }

    /// As one row of RON.
    pub fn text(&self) -> String {
        // For a nonempty row the parentheses replace the first separator.
        let len = self.0.iter().map(|(k, v)| k.len() + v.get_ron().len() + 4).sum::<usize>();
        let mut text = String::with_capacity(len.max(2));
        text.push('(');
        for (i, (name, value)) in self.0.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            text.push_str(name);
            text.push_str(": ");
            text.push_str(value.get_ron());
        }
        text.push(')');
        text
    }

    pub fn get(&self, name: &str) -> Option<&RawValue> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| &**v)
    }

    /// One field given a value: in its place if it is there, at the end
    /// if not.
    pub fn set(&mut self, name: &str, value: Box<RawValue>) {
        match self.0.iter_mut().find(|(k, _)| k == name) {
            Some((_, v)) => *v = value,
            None => self.0.push((name.to_string(), value)),
        }
    }

    /// The fields `stronger` has laid over these, each whole.
    pub fn overlay(&mut self, stronger: &Fields) {
        for (name, value) in &stronger.0 {
            self.set(name, value.clone());
        }
    }
}

/// Keep individually written fields identical to those in a whole part.
fn authored_value(text: &str) -> Result<Box<RawValue>> {
    raw(&crate::text::canon_with(text, |word| if word == "r#None" { "None" } else { word }))
}

pub(crate) fn authored_field<T: Serialize>(value: &T) -> Result<Box<RawValue>> {
    authored_value(&ron::to_string(value)?)
}

/// A value as the RON its type writes.
pub fn raw_of<T: Serialize>(value: &T) -> Result<Box<RawValue>> {
    RawValue::from_rust(value).map_err(|e| anyhow!("{e}"))
}

/// A value written as RON, checked: what a command line hands over for a
/// field.
pub fn raw(text: &str) -> Result<Box<RawValue>> {
    RawValue::from_boxed_ron(text.into()).map(RawValue::trim_boxed).map_err(|e| anyhow!("not a value ({}): {text}", e.code))
}

/// A row of a layer's file: for saying where it is written.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Spot<'a> {
    Def { kind: &'a str, name: &'a str },
    Part { id: &'a str, kind: &'a str },
    OverDef { kind: &'a str, name: &'a str },
    OverPart { id: &'a str, kind: &'a str },
}

/// A layer's file read once more for where its rows are written and
/// nothing else: each row as the piece of the file's text it is, so that
/// where the piece begins is where the row is. (Done when there is
/// something to say of a row, and not as a file is opened.)
#[derive(Deserialize)]
struct Whereabouts<'a> {
    #[serde(borrow, default)]
    defs: Table<Table<&'a RawValue>>,
    #[serde(borrow, default)]
    entities: Vec<WhereRecord<'a>>,
    #[serde(borrow, default)]
    over: WhereOver<'a>,
}

#[derive(Deserialize)]
struct WhereRecord<'a> {
    id: String,
    #[serde(borrow, default)]
    parts: Table<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct WhereOver<'a> {
    #[serde(borrow, default)]
    defs: Table<Table<&'a RawValue>>,
    #[serde(borrow, default)]
    entities: Table<WhereOverRec<'a>>,
}

#[derive(Deserialize)]
struct WhereOverRec<'a> {
    #[serde(borrow, default)]
    parts: Table<&'a RawValue>,
}

/// Where a row of the layer file at `path` is written, for a message:
/// the file and the line - of the row, or of one field of it. The file
/// alone if the row is not to be found in it (a layer that code made has
/// no file at all). `called`: what a kind is called now, for a file that
/// says a name the kind used to have.
pub(crate) fn whereabouts(path: &Path, spot: Spot, field: Option<&str>, called: &dyn Fn(&str) -> String) -> String {
    let line = || -> Option<usize> {
        let text = std::fs::read_to_string(path).ok()?;
        let file: Whereabouts = ron::from_str(&text).ok()?;
        // (a row by its name; a part by its kind, whatever the file calls
        // the kind)
        fn row_of<'t>(table: &Table<&'t RawValue>, key: &str, called: Option<&dyn Fn(&str) -> String>) -> Option<&'t RawValue> {
            table.iter().find(|(k, _)| called.map_or(*k == key, |called| called(k) == key)).map(|(_, raw)| *raw)
        }
        fn table_of<'t>(tables: &Table<Table<&'t RawValue>>, kind: &str, name: &str, called: &dyn Fn(&str) -> String) -> Option<&'t RawValue> {
            tables.0.iter().filter(|(k, _)| called(k) == kind).find_map(|(_, rows)| row_of(rows, name, None))
        }
        let raw: &RawValue = match spot {
            Spot::Def { kind, name } => table_of(&file.defs, kind, name, called)?,
            Spot::OverDef { kind, name } => table_of(&file.over.defs, kind, name, called)?,
            Spot::Part { id, kind } => row_of(&file.entities.iter().find(|r| r.id == id)?.parts, kind, Some(called))?,
            Spot::OverPart { id, kind } => row_of(file.over.entities.get(id).map(|r| &r.parts)?, kind, Some(called))?,
        };
        let row = raw.trim().get_ron();
        // (the piece is of the text it was read from: where it begins in
        // it is how far its first byte is from the text's)
        let begins = (row.as_ptr() as usize).checked_sub(text.as_ptr() as usize).filter(|at| *at <= text.len())?;
        let at = match field {
            Some(field) => begins + crate::text::field_at(row, field)?,
            None => begins,
        };
        Some(crate::text::line_of(&text, at))
    };
    match line() {
        Some(line) => format!("{}:{line}", path.display()),
        None => path.display().to_string(),
    }
}

impl Layer {
    /// A layer with nothing in it yet: what registered code that makes
    /// one starts from.
    pub fn new(name: &str, role: Role) -> Layer {
        Layer {
            path: PathBuf::new(),
            heading: String::new(),
            format: FORMAT,
            name: name.to_string(),
            role,
            needs: Vec::new(),
            kinds: BTreeMap::new(),
            region: None,
            reach: None,
            layers: Vec::new(),
            defs: Table::default(),
            entities: Vec::new(),
            over: Over::default(),
            extra: BTreeMap::new(),
        }
    }

    pub fn read(path: &Path) -> Result<Layer> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Layer::parse(path, &text)
    }

    /// `text` as the layer file at `path` (which is not opened).
    pub fn parse(path: &Path, text: &str) -> Result<Layer> {
        let mut layer: Layer = ron::from_str(text).map_err(|e| anyhow!("{}:{e}", path.display()))?;
        ensure!(
            layer.format == FORMAT,
            "{}: format {} (this build reads format {FORMAT})",
            path.display(),
            layer.format
        );
        layer.path = path.to_path_buf();
        layer.heading = crate::text::heading(text).to_string();
        Ok(layer)
    }

    /// One more definition.
    pub fn define<T: Serialize>(&mut self, kind: &str, name: &str, row: &T) -> Result<()> {
        self.defs.entry(kind).0.push((name.to_string(), Fields::of(row)?));
        Ok(())
    }
}

impl Record {
    pub fn new(id: &str, name: &str) -> Record {
        Record {
            id: IdText(id.to_string()),
            from: None,
            name: name.to_string(),
            parent: None,
            tags: Vec::new(),
            off: false,
            parts: Table::default(),
        }
    }

    /// Link this entity to a named template definition.
    pub fn instance_of(mut self, name: impl Into<String>) -> Self {
        self.from = Some(name.into());
        self
    }

    /// One more part, by its kind's name.
    pub fn with<T: crate::Part>(mut self, part: &T) -> Result<Record> {
        ensure!(self.parts.get(T::NAME).is_none(), "the entity \"{}\" is given a {} twice", self.id, T::NAME);
        self.parts.0.push((T::NAME.to_string(), Fields::of(part)?));
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, Debug, PartialEq, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Probe {
        a: f32,
        at: [f64; 3],
        name: String,
        maybe: Option<(u32, bool)>,
        which: Which,
    }

    #[derive(Serialize, Deserialize, Debug, PartialEq, Default)]
    enum Which {
        #[default]
        None,
        Turned(f32, f32),
        Named { by: String },
    }

    /// The capture the format stands on: a struct's fields come back as
    /// their names and the text they were written in - comments and all
    /// inside a value, none about it.
    #[test]
    fn a_rows_fields_are_names_over_text() {
        let f: Fields = ron::from_str(
            "( a: 1.5, // how much\n at: (1.0, /* up */ 2.0, 3.0),\n which: Named(by: \"x, y\"), )",
        )
        .unwrap();
        let got: Vec<(&str, &str)> = f.0.iter().map(|(k, v)| (k.as_str(), v.get_ron())).collect();
        assert_eq!(got, [("a", "1.5"), ("at", "(1.0, /* up */ 2.0, 3.0)"), ("which", "Named(by: \"x, y\")")]);
        // no fields at all is written ()
        assert_eq!(ron::from_str::<Fields>("()").unwrap(), Fields::default());
        // and a struct's name is not part of a row
        assert!(ron::from_str::<Fields>("Probe(a: 1.0)").is_err());
    }

    /// Typed read: a field left out has the default; an unknown one is an
    /// error; and what a value writes reads back as itself, bit for bit.
    #[test]
    fn fields_read_as_their_kind_and_write_back() {
        let f: Fields = ron::from_str("(a: 0.1, which: Turned(30.0, -4.0))").unwrap();
        let p: Probe = f.to().unwrap();
        assert_eq!(p, Probe { a: 0.1, which: Which::Turned(30.0, -4.0), ..Default::default() });
        assert!(ron::from_str::<Fields>("(a: 0.1, b: 2)").unwrap().to::<Probe>().is_err());

        let odd = Probe {
            a: 1.1e-5,
            at: [30128.0f32 as f64, 1353.9742f32 as f64, -0.0],
            name: "a \"name\"".into(),
            maybe: Some((7, true)),
            which: Which::Named { by: "who".into() },
        };
        let back: Probe = Fields::of(&odd).unwrap().to().unwrap();
        assert_eq!(back.a.to_bits(), odd.a.to_bits());
        assert_eq!(back.at.map(f64::to_bits), odd.at.map(f64::to_bits));
        assert_eq!(back, odd);
        assert_eq!(Fields::of(&Probe::default()).unwrap().to::<Probe>().unwrap(), Probe::default());
    }

    #[test]
    fn stronger_fields_lie_over_weaker_ones() {
        let mut f: Fields = ron::from_str("(a: 1.0, name: \"under\")").unwrap();
        f.overlay(&ron::from_str("(name: \"over\", maybe: Some((1, false)))").unwrap());
        assert_eq!(f.text(), "(a: 1.0, name: \"over\", maybe: Some((1, false)))");
        assert!(raw("Some((1, ").is_err());
        assert_eq!(raw(" 1e-5 ").unwrap().get_ron(), "1e-5");
    }

    /// A whole file: a scene that is four lines, asking registered code
    /// for its one layer; and a layer with every section in it.
    #[test]
    fn a_layer_file_is_read() {
        let l = Layer::parse(
            Path::new("moor.scene.ron"),
            "(format: 1, name: \"moor\", role: Scene, needs: [\"harrow\"],\n layers: [Made(by: \"harrow:moor\", with: (seed: 1337, depth: 10))])",
        )
        .unwrap();
        assert_eq!((l.name.as_str(), l.role, l.needs.as_slice()), ("moor", Role::Scene, &["harrow".to_string()][..]));
        match &l.layers[0] {
            LayerRef::Made { by, with } => assert_eq!((by.as_str(), with.get_ron()), ("harrow:moor", "(seed: 1337, depth: 10)")),
            other => panic!("{other:?}"),
        }

        let l = Layer::parse(
            Path::new("x.layer.ron"),
            r#"(
                format: 1, name: "x", role: Layer,
                layers: [File("under.defs.ron")],
                defs: { "world": { "main": (depth: 7) }, "thing": { "b": (), "a": (n: 1) } },
                entities: [
                    (id: "post", name: "lantern post", parts: { "Transform": (at: (1.0, 2.0, 3.0)) }),
                    (id: "lantern", parent: Some("post"), tags: ["lit"], parts: {}),
                ],
                over: (
                    defs: { "world": { "main": (depth: 8) } },
                    entities: { "post": (off: Some(true), parent: Some(None), parts: { "Transform": (scale: 2.0) }, without: ["Light"]) },
                    hide: { "layer": ["forest"] },
                ),
                extra: { "viewer": (build: "rock") },
            )"#,
        )
        .unwrap();
        // the order written is the order kept
        let things: Vec<&str> = l.defs.get("thing").unwrap().iter().map(|(k, _)| k).collect();
        assert_eq!(things, ["b", "a"]);
        assert_eq!(l.entities[1].parent, Some(IdText("post".into())));
        let post = l.over.entities.get("post").unwrap();
        assert_eq!((post.off, &post.parent, post.without.len()), (Some(true), &Some(None), 1));
        assert_eq!(l.over.hide.get("layer").unwrap(), &["forest".to_string()]);
        assert_eq!(l.extra["viewer"].get_ron().trim(), "(build: \"rock\")");
        // a section this format has not is an error, with the file's name and the place
        let e = Layer::parse(Path::new("y.layer.ron"), "(format: 1, name: \"y\", role: Layer, entites: [])").unwrap_err();
        assert!(e.to_string().starts_with("y.layer.ron:1:"), "{e}");
        assert!(Layer::parse(Path::new("z.layer.ron"), "(format: 2, name: \"z\", role: Layer)").is_err());
    }
}
