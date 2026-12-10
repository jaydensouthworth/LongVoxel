//! A number for a value: what a cached world is keyed by.
//!
//! The parameters of a generator are hashed after they have been read
//! into their own type, with every field the file left out filled in:
//! through a serde `Serializer` that writes nothing and hashes what it is
//! handed. So a default that changes in the code moves the key, and how
//! a number happens to be written in a file (`0.5`, `0.50`, left out
//! because it is the default) does not.

use serde::ser::{self, Serialize};

/// FNV-1a over what it is fed, each thing with what kind of thing it is
/// in front of it.
#[derive(Clone)]
pub struct KeyHasher(u64);

impl Default for KeyHasher {
    fn default() -> Self {
        KeyHasher(0xcbf2_9ce4_8422_2325)
    }
}

impl KeyHasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    /// (its length first: "ab", "c" is not "a", "bc")
    pub fn str(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.bytes(s.as_bytes());
    }

    pub fn value<T: Serialize + ?Sized>(&mut self, v: &T) {
        // (nothing here fails: the only error there is, is a type that
        // says so itself)
        v.serialize(&mut *self).expect("hashing a value");
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// The key of one value.
pub fn of<T: Serialize + ?Sized>(v: &T) -> u64 {
    let mut h = KeyHasher::new();
    h.value(v);
    h.finish()
}

/// What a type being hashed may say went wrong (the hasher itself says
/// nothing).
#[derive(Debug)]
pub struct Unhashed(String);

impl std::fmt::Display for Unhashed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unhashed {}

impl ser::Error for Unhashed {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Unhashed(msg.to_string())
    }
}

type Done = Result<(), Unhashed>;

impl KeyHasher {
    fn tagged(&mut self, tag: u8, bytes: &[u8]) -> Done {
        self.bytes(&[tag]);
        self.bytes(bytes);
        Ok(())
    }
}

impl ser::Serializer for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, v: bool) -> Done {
        self.tagged(1, &[v as u8])
    }
    // (a whole number is the number, whatever width its type has: a field
    // widened from u32 to u64 is the same world)
    fn serialize_i8(self, v: i8) -> Done {
        self.serialize_i64(v as i64)
    }
    fn serialize_i16(self, v: i16) -> Done {
        self.serialize_i64(v as i64)
    }
    fn serialize_i32(self, v: i32) -> Done {
        self.serialize_i64(v as i64)
    }
    fn serialize_i64(self, v: i64) -> Done {
        self.tagged(2, &v.to_le_bytes())
    }
    fn serialize_u8(self, v: u8) -> Done {
        self.serialize_u64(v as u64)
    }
    fn serialize_u16(self, v: u16) -> Done {
        self.serialize_u64(v as u64)
    }
    fn serialize_u32(self, v: u32) -> Done {
        self.serialize_u64(v as u64)
    }
    fn serialize_u64(self, v: u64) -> Done {
        self.tagged(3, &v.to_le_bytes())
    }
    // (a float is its bits: f32 and f64 apart, since the arithmetic done
    // with them is)
    fn serialize_f32(self, v: f32) -> Done {
        self.tagged(4, &v.to_bits().to_le_bytes())
    }
    fn serialize_f64(self, v: f64) -> Done {
        self.tagged(5, &v.to_bits().to_le_bytes())
    }
    fn serialize_char(self, v: char) -> Done {
        self.tagged(6, &(v as u32).to_le_bytes())
    }
    fn serialize_str(self, v: &str) -> Done {
        self.bytes(&[7]);
        self.str(v);
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> Done {
        self.bytes(&[8]);
        self.u64(v.len() as u64);
        self.bytes(v);
        Ok(())
    }
    fn serialize_none(self) -> Done {
        self.tagged(9, &[])
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Done {
        self.bytes(&[10]);
        v.serialize(self)
    }
    fn serialize_unit(self) -> Done {
        self.tagged(11, &[])
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Done {
        self.tagged(11, &[])
    }
    fn serialize_unit_variant(self, _name: &'static str, _index: u32, variant: &'static str) -> Done {
        self.bytes(&[12]);
        self.str(variant);
        Ok(())
    }
    // (a newtype is what it holds - and text kept as written, which ron
    // hands over as a newtype of its own, is that text)
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _name: &'static str, v: &T) -> Done {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(self, _name: &'static str, _index: u32, variant: &'static str, v: &T) -> Done {
        self.bytes(&[12]);
        self.str(variant);
        v.serialize(self)
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self, Unhashed> {
        self.bytes(&[13]);
        self.u64(len.map_or(u64::MAX, |n| n as u64));
        Ok(self)
    }
    fn serialize_tuple(self, len: usize) -> Result<Self, Unhashed> {
        self.bytes(&[14]);
        self.u64(len as u64);
        Ok(self)
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Self, Unhashed> {
        self.serialize_tuple(len)
    }
    fn serialize_tuple_variant(self, _name: &'static str, _index: u32, variant: &'static str, len: usize) -> Result<Self, Unhashed> {
        self.bytes(&[12]);
        self.str(variant);
        self.serialize_tuple(len)
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self, Unhashed> {
        self.bytes(&[15]);
        self.u64(len.map_or(u64::MAX, |n| n as u64));
        Ok(self)
    }
    // (a struct is its fields by name, not its own name: a type renamed
    // is the same world)
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Self, Unhashed> {
        self.bytes(&[16]);
        self.u64(len as u64);
        Ok(self)
    }
    fn serialize_struct_variant(self, _name: &'static str, _index: u32, variant: &'static str, len: usize) -> Result<Self, Unhashed> {
        self.bytes(&[12]);
        self.str(variant);
        self.serialize_struct("", len)
    }
}

impl ser::SerializeSeq for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Done {
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTuple for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Done {
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTupleStruct for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Done {
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTupleVariant for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Done {
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeMap for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, k: &T) -> Done {
        k.serialize(&mut **self)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Done {
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeStruct for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, v: &T) -> Done {
        self.str(name);
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeStructVariant for &mut KeyHasher {
    type Ok = ();
    type Error = Unhashed;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, v: &T) -> Done {
        self.str(name);
        v.serialize(&mut **self)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    #[derive(Serialize, Clone, PartialEq)]
    struct P {
        a: f64,
        b: u32,
        names: Vec<String>,
        which: Option<W>,
    }

    #[derive(Serialize, Clone, PartialEq)]
    enum W {
        One,
        Two(f32, f32),
        Three { deep: bool },
    }

    #[test]
    fn a_value_has_one_key_and_another_value_another() {
        let p = P { a: 0.5, b: 3, names: vec!["ab".into(), "c".into()], which: Some(W::Two(1.0, 2.0)) };
        let k = of(&p);
        assert_eq!(k, of(&p.clone()));
        let others = [
            P { a: 0.25, ..p.clone() },
            P { a: -0.5, ..p.clone() },
            P { b: 4, ..p.clone() },
            P { names: vec!["a".into(), "bc".into()], ..p.clone() },
            P { names: vec!["ab".into()], ..p.clone() },
            P { which: None, ..p.clone() },
            P { which: Some(W::One), ..p.clone() },
            P { which: Some(W::Two(2.0, 1.0)), ..p.clone() },
            P { which: Some(W::Three { deep: true }), ..p.clone() },
            P { which: Some(W::Three { deep: false }), ..p.clone() },
        ];
        let mut keys: Vec<u64> = others.iter().map(of).collect();
        keys.push(k);
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), others.len() + 1);
    }
}
