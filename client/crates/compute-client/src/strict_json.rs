use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};

const MAX_JSON_VALUES: usize = 1_000_000;

pub(crate) fn parse(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice::<UniqueJson>(bytes).map(|json| json.0)
}

// Reject repeated object keys before interpreting any tool arguments.
struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut remaining = MAX_JSON_VALUES;
        JsonBudget(&mut remaining).deserialize(input)
    }
}

// A frame containing millions of short values can use much more memory than
// its byte length. Charge a single shared budget across every nested value.
struct JsonBudget<'a>(&'a mut usize);

impl<'de> DeserializeSeed<'de> for JsonBudget<'_> {
    type Value = UniqueJson;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Self::Value, D::Error> {
        *self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| D::Error::custom("too many JSON values"))?;
        struct UniqueVisitor<'a>(&'a mut usize);

        impl<'de> Visitor<'de> for UniqueVisitor<'_> {
            type Value = UniqueJson;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("JSON with unique object keys")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
                let mut object = Map::new();
                while let Some(key) = input.next_key::<String>()? {
                    if object.contains_key(&key) {
                        return Err(A::Error::custom("duplicate JSON key"));
                    }
                    object.insert(key, input.next_value_seed(JsonBudget(self.0))?.0);
                }
                Ok(UniqueJson(Value::Object(object)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = input.next_element_seed(JsonBudget(self.0))? {
                    values.push(value.0);
                }
                Ok(UniqueJson(Value::Array(values)))
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
        }

        input.deserialize_any(UniqueVisitor(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicate_keys_inside_arrays_and_confirmations() {
        for frame in [
            r#"{"method":"ping","method":"tools/call"}"#,
            r#"{"params":{"arguments":{"confirm":false,"confi\u0072m":true}}}"#,
            r#"{"requests":[{"request_id":1,"request_id":2}]}"#,
        ] {
            assert!(serde_json::from_str::<UniqueJson>(frame).is_err());
        }
        let frame =
            r#"{"jsonrpc":"2.0","id":"one","params":{"arguments":{"a":[1,-4,2.5,null,true]}}}"#;
        let parsed = serde_json::from_str::<UniqueJson>(frame).unwrap();
        assert_eq!(parsed.0, serde_json::from_str::<Value>(frame).unwrap());
    }

    #[test]
    fn nested_values_share_one_frame_budget() {
        let frame = r#"{"a":[1,2]}"#;
        for (limit, valid) in [(3, false), (4, true)] {
            let mut remaining = limit;
            let mut input = serde_json::Deserializer::from_str(frame);
            assert_eq!(
                JsonBudget(&mut remaining).deserialize(&mut input).is_ok(),
                valid
            );
        }
    }
}
