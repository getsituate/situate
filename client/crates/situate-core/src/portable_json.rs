use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor},
};
use std::{fmt, marker::PhantomData};

pub(crate) struct Limits {
    pub(crate) records: usize,
    pub(crate) bytes: usize,
}

pub(crate) trait Record: Sized {
    fn read<'de, A: MapAccess<'de>>(map: A, budget: &mut Budget) -> Result<Self, A::Error>;
}

pub(crate) struct Budget {
    records: usize,
    remaining: usize,
}

impl Budget {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            records: limits.records,
            remaining: limits.bytes,
        }
    }

    pub(crate) fn charge<E: Error>(&mut self, len: usize) -> Result<(), E> {
        self.remaining = self.remaining.checked_sub(len).ok_or_else(limit)?;
        Ok(())
    }

    pub(crate) fn object<'de, T: Record, D: Deserializer<'de>>(
        &mut self,
        decoder: D,
    ) -> Result<T, D::Error> {
        self.seed(Object(PhantomData)).deserialize(decoder)
    }

    pub(crate) fn list<'a, 'de, T: Record + 'a>(
        &'a mut self,
    ) -> impl DeserializeSeed<'de, Value = Vec<T>> + 'a {
        self.seed(List {
            max: self.records,
            item: Object(PhantomData),
        })
    }

    pub(crate) fn optional_list<'a, 'de, T: Record + 'a>(
        &'a mut self,
    ) -> impl DeserializeSeed<'de, Value = Option<Vec<T>>> + 'a {
        self.seed(Optional(List {
            max: self.records,
            item: Object(PhantomData),
        }))
    }

    pub(crate) fn text<'de>(
        &mut self,
        max: usize,
    ) -> impl DeserializeSeed<'de, Value = String> + '_ {
        self.seed(Text { max, payload: true })
    }

    pub(crate) fn name<'de>(
        &mut self,
        max: usize,
    ) -> impl DeserializeSeed<'de, Value = String> + '_ {
        self.seed(Text {
            max,
            payload: false,
        })
    }

    pub(crate) fn bytes<'de>(
        &mut self,
        max: usize,
    ) -> impl DeserializeSeed<'de, Value = Vec<u8>> + '_ {
        self.seed(List {
            max: max.min(self.remaining),
            item: Byte,
        })
    }

    pub(crate) fn optional_bytes<'de>(
        &mut self,
        max: usize,
    ) -> impl DeserializeSeed<'de, Value = Option<Vec<u8>>> + '_ {
        self.seed(Optional(List {
            max: max.min(self.remaining),
            item: Byte,
        }))
    }

    fn seed<T>(&mut self, policy: T) -> Seed<'_, T> {
        Seed {
            budget: self,
            policy,
        }
    }
}

fn limit<E: Error>() -> E {
    E::custom("portable JSON exceeds record or byte limits")
}

pub(crate) fn field<'de, A: MapAccess<'de>, T>(
    field: &mut Option<T>,
    map: &mut A,
    key: &'static str,
    read: impl FnOnce(&mut A) -> Result<T, A::Error>,
) -> Result<(), A::Error> {
    if field.is_some() {
        return Err(A::Error::duplicate_field(key));
    }
    *field = Some(read(map)?);
    Ok(())
}

trait Policy<'de>: Sized {
    type Value;
    fn read<D: Deserializer<'de>>(
        self,
        budget: &mut Budget,
        decoder: D,
    ) -> Result<Self::Value, D::Error>;
}

struct Seed<'a, T> {
    budget: &'a mut Budget,
    policy: T,
}

impl<'de, T: Policy<'de>> DeserializeSeed<'de> for Seed<'_, T> {
    type Value = T::Value;
    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        self.policy.read(self.budget, decoder)
    }
}

struct Object<T>(PhantomData<fn() -> T>);

impl<T> Copy for Object<T> {}

impl<T> Clone for Object<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'de, T: Record> Policy<'de> for Object<T> {
    type Value = T;
    fn read<D: Deserializer<'de>>(self, budget: &mut Budget, decoder: D) -> Result<T, D::Error> {
        decoder.deserialize_map(budget.seed(self))
    }
}

impl<'de, T: Record> Visitor<'de> for Seed<'_, Object<T>> {
    type Value = T;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a portable record")
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::read(map, self.budget)
    }
}

struct List<T> {
    max: usize,
    item: T,
}

impl<'de, T: Policy<'de> + Copy> Policy<'de> for List<T> {
    type Value = Vec<T::Value>;
    fn read<D: Deserializer<'de>>(
        self,
        budget: &mut Budget,
        decoder: D,
    ) -> Result<Self::Value, D::Error> {
        decoder.deserialize_seq(budget.seed(self))
    }
}

impl<'de, T: Policy<'de> + Copy> Visitor<'de> for Seed<'_, List<T>> {
    type Value = Vec<T::Value>;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a bounded list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self.budget.seed(Element {
            allowed: items.len() < self.policy.max,
            value: self.policy.item,
        }))? {
            items.push(item);
        }
        Ok(items)
    }
}

struct Element<T> {
    allowed: bool,
    value: T,
}

impl<'de, T: Policy<'de>> Policy<'de> for Element<T> {
    type Value = T::Value;
    fn read<D: Deserializer<'de>>(
        self,
        budget: &mut Budget,
        decoder: D,
    ) -> Result<Self::Value, D::Error> {
        // Serde calls the seed only when an element is present.
        if !self.allowed {
            return Err(limit());
        }
        self.value.read(budget, decoder)
    }
}

struct Optional<T>(T);

impl<'de, T: Policy<'de>> Policy<'de> for Optional<T> {
    type Value = Option<T::Value>;
    fn read<D: Deserializer<'de>>(
        self,
        budget: &mut Budget,
        decoder: D,
    ) -> Result<Self::Value, D::Error> {
        decoder.deserialize_option(budget.seed(self))
    }
}

impl<'de, T: Policy<'de>> Visitor<'de> for Seed<'_, Optional<T>> {
    type Value = Option<T::Value>;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("null or a portable value")
    }
    fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_some<D: Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        self.policy.0.read(self.budget, decoder).map(Some)
    }
}

struct Text {
    max: usize,
    payload: bool,
}

impl<'de> Policy<'de> for Text {
    type Value = String;
    fn read<D: Deserializer<'de>>(
        self,
        budget: &mut Budget,
        decoder: D,
    ) -> Result<String, D::Error> {
        decoder.deserialize_str(budget.seed(self))
    }
}

impl<'de> Visitor<'de> for Seed<'_, Text> {
    type Value = String;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("bounded JSON text")
    }
    fn visit_str<E: Error>(self, text: &str) -> Result<String, E> {
        if text.len() > self.policy.max {
            return Err(limit());
        }
        if self.policy.payload {
            self.budget.charge(text.len())?;
        }
        Ok(text.to_owned())
    }
}

#[derive(Clone, Copy)]
struct Byte;

impl<'de> Policy<'de> for Byte {
    type Value = u8;
    fn read<D: Deserializer<'de>>(self, budget: &mut Budget, decoder: D) -> Result<u8, D::Error> {
        budget.charge(1)?;
        u8::deserialize(decoder)
    }
}
