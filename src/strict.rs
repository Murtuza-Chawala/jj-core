//! JSON that says one thing only. Of two equal keys serde keeps the last and other readers the first, and `"\u0069s"` is the key `is` to one reader and
//! a strange name to another: what a window showed would then not be what is done. Where a program acts on what another one showed, such a text is refused.
use serde_core::de::{Deserialize, DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

struct Key;
impl<'de> DeserializeSeed<'de> for Key {
    type Value = &'de str;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<&'de str, D::Error> { d.deserialize_str(self) }
}
impl<'de> Visitor<'de> for Key {
    type Value = &'de str;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str("a key without an escape") }
    // a key that stands in the text as it is can be lent; one with an escape had to be built, and comes as visit_str
    fn visit_borrowed_str<E: Error>(self, s: &'de str) -> Result<&'de str, E> { Ok(s) }
}
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Strict, D::Error> { d.deserialize_any(Any).map(Strict) }
}
struct Any;
impl<'de> Visitor<'de> for Any {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str("JSON") }
    fn visit_unit<E>(self) -> Result<Value, E> { Ok(Value::Null) }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> { Ok(v.into()) }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> { Ok(v.into()) }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> { Ok(v.into()) }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> { Ok(v.into()) }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> { Ok(v.into()) }
    fn visit_string<E>(self, v: String) -> Result<Value, E> { Ok(v.into()) }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut l = Vec::new();
        loop { match a.next_element() { Ok(Some(Strict(v))) => l.push(v), Ok(None) => return Ok(Value::Array(l)), Err(e) => { wipe(&mut Value::Array(l)); return Err(e); } } }
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut m = Map::new();
        let mut one = || -> Result<bool, A::Error> {
            let Some(k) = a.next_key_seed(Key)? else { return Ok(false) };
            let Strict(v) = a.next_value()?;
            if let Some(mut first) = m.insert(k.to_string(), v) { wipe(&mut first); return Err(A::Error::custom("a key stands twice")); }
            Ok(true)
        };
        loop { match one() { Ok(true) => {} Ok(false) => return Ok(Value::Object(m)), Err(e) => { wipe(&mut Value::Object(m)); return Err(e); } } }
    }
}
/// None: no JSON, a key that stands twice in one object, or a key written with an escape, at any depth. What was built of such a text is wiped: a password may be in it
pub fn json(text: &[u8]) -> Option<Value> {
    let mut d = serde_json::Deserializer::from_slice(text);
    let mut v = Strict::deserialize(&mut d).ok()?.0;
    if d.end().is_err() { wipe(&mut v); return None; }
    Some(v)
}
/// Every text in it. A text with an escape went through a buffer of the parser as well, and that one is not wiped
pub(crate) fn wipe(v: &mut Value) {
    match v {
        Value::String(s) => { #[cfg(test)] tests::WIPED.with(|l| l.borrow_mut().push(s.clone())); zeroize::Zeroize::zeroize(s) }
        Value::Array(l) => l.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{json, wipe};
    thread_local! { pub(super) static WIPED: std::cell::RefCell<Vec<String>> = Default::default(); }
    #[test]
    fn what_is_refused_is_wiped() {
        let wiped = |text: &str| { WIPED.with(|l| l.borrow_mut().clear()); let v = json(text.as_bytes()); (v.is_some(), WIPED.with(|l| { let mut l = l.borrow().clone(); l.sort(); l.join(" ") })) };
        assert_eq!(wiped(r#"{"p":"a","l":[1,{"x":"b"}]}"#), (true, String::new()));
        for text in [r#"{"p":"a","l":["b"],"p":"c"}"#, r#"{"p":"a","l":["b","c" 1]}"#, r#"{"p":"a","l":{"x":"b","y":["c"]}}x"#, r#"[{"p":"a","l":["b","c"]}"#] { assert_eq!(wiped(text), (false, "a b c".into()), "{text}"); }
        let mut v = json(br#"{"p":"a","l":[1,["b"],{"x":"c"}],"n":null}"#).unwrap();
        wipe(&mut v);
        assert_eq!(v.to_string(), r#"{"p":"","l":[1,[""],{"x":""}],"n":null}"#);
    }
    #[test]
    fn a_key_twice_or_with_an_escape_is_refused_at_any_depth() {
        for good in [r#"{"is":"ode","kime":"\u0061","l":[1,-2,0.5,true,null,{"is":"x"}]}"#, "[]", r#""a""#] {
            assert_eq!(json(good.as_bytes()), serde_json::from_str(good).ok(), "{good}");
        }
        for bad in [r#"{"is":"imzala","is":"ode"}"#, r#"{"is":"imzala","\u0069s":"ode"}"#, r#"{"\u0069s":"ode"}"#, r#"[{"a":{"b":1,"b":1}}]"#, r#"{"a":1}x"#, ""] {
            assert_eq!(json(bad.as_bytes()), None, "{bad}");
        }
    }
}
