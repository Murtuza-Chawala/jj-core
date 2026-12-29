//! What the prober asks a node. An answer is read as it comes, and only the fields that are named here are kept. Reading costs memory for one text at a time and for open brackets, and
//! both have a limit (`Lean`): so an answer costs the same memory however long it is. Every request has its whole time and its size, whatever was asked before it.
use serde_core::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Map, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Why there is no answer that can be used
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    /// it says no, or something that is no answer to this
    Bad,
    /// nothing came in the time that the request has
    Silent,
    /// it began, and was longer in bytes or in time than an answer may be, or had more open brackets or a longer number than one may have
    Cut,
    /// nobody was asked: the prober itself had no place or no thread to look the name up
    Here,
    /// the system says for certain that there is no such name (`for_certain`)
    NoName,
    /// the name led nowhere, and whether there is one is not known: nobody answered in time, or the system does not tell the two apart
    Unknown,
}
/// Does this system say whether there is no such name, or whether the lookup itself failed? Linux does: `getaddrinfo` gives EAI_NONAME or EAI_NODATA for an answer of the name
/// server, and EAI_AGAIN if none came. Windows says "no such host" (11001) also when the computer has no network, and macOS does the same.
pub const TELLS: bool = cfg!(target_os = "linux");
/// Is this error the certain word that there is no such name, or no address at it?
#[cfg(target_os = "linux")]
fn for_certain(e: &std::io::Error) -> bool {
    let said = e.to_string();
    // the library gives the number of the error only as its text; -5 is EAI_NODATA
    [libc::EAI_NONAME, -5].iter().any(|n| { let text = unsafe { std::ffi::CStr::from_ptr(libc::gai_strerror(*n)) }.to_string_lossy(); !text.is_empty() && said.ends_with(&*text) })
}
#[cfg(not(target_os = "linux"))]
fn for_certain(_: &std::io::Error) -> bool { false }
fn find(server: &str) -> Result<SocketAddr, No> {
    match server.to_socket_addrs() { Ok(mut l) => l.next().ok_or(No::Unknown), Err(e) => Err(if for_certain(&e) { No::NoName } else { No::Unknown }) }
}

/// What is kept of an answer
pub enum Keep {
    /// a text of so many bytes at most, a number, true, false or null. Anything else becomes an empty list
    One(usize),
    /// an object with these fields
    Of(&'static [(&'static str, Keep)]),
    /// a list of so many of these at most; null if there are more, or if it is no list
    List(usize, &'static Keep),
}
fn nothing() -> Value { Value::Array(Vec::new()) }
fn pass_list<'de, A: SeqAccess<'de>>(mut l: A) -> Result<(), A::Error> { while l.next_element::<IgnoredAny>()?.is_some() {} Ok(()) }
fn pass_object<'de, A: MapAccess<'de>>(mut m: A) -> Result<(), A::Error> { while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {} Ok(()) }
impl Keep {
    fn other(&self) -> Value { if let Keep::List(..) = self { Value::Null } else { nothing() } }
    fn one(&self, v: Value) -> Value { if let Keep::List(..) = self { Value::Null } else { v } }
}
impl<'de> DeserializeSeed<'de> for &Keep {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> { d.deserialize_any(self) }
}
impl<'de> Visitor<'de> for &Keep {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("JSON") }
    fn visit_bool<E: Error>(self, x: bool) -> Result<Value, E> { Ok(self.one(json!(x))) }
    fn visit_i64<E: Error>(self, x: i64) -> Result<Value, E> { Ok(self.one(json!(x))) }
    fn visit_u64<E: Error>(self, x: u64) -> Result<Value, E> { Ok(self.one(json!(x))) }
    fn visit_f64<E: Error>(self, x: f64) -> Result<Value, E> { Ok(self.one(json!(x))) }
    fn visit_unit<E: Error>(self) -> Result<Value, E> { Ok(Value::Null) }
    fn visit_str<E: Error>(self, x: &str) -> Result<Value, E> { Ok(match self { Keep::One(most) if x.len() <= *most => json!(x), _ => self.other() }) }
    fn visit_seq<A: SeqAccess<'de>>(self, mut l: A) -> Result<Value, A::Error> {
        let Keep::List(most, of) = self else { pass_list(l)?; return Ok(nothing()) };
        let mut out = Vec::new();
        while out.len() < *most { match l.next_element_seed(*of)? { Some(x) => out.push(x), None => return Ok(Value::Array(out)) } }
        if l.next_element::<IgnoredAny>()?.is_none() { return Ok(Value::Array(out)); }
        pass_list(l)?;
        Ok(Value::Null)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Value, A::Error> {
        let Keep::Of(fields) = self else { pass_object(m)?; return Ok(self.other()) };
        let mut out = Map::new();
        while let Some(i) = m.next_key_seed(Name(fields))? {
            match i { Some(i) => { let x = m.next_value_seed(&fields[i].1)?; out.insert(fields[i].0.into(), x); } None => { m.next_value::<IgnoredAny>()?; } }
        }
        Ok(Value::Object(out))
    }
}
/// Which of the fields this key names
struct Name(&'static [(&'static str, Keep)]);
impl<'de> DeserializeSeed<'de> for Name { type Value = Option<usize>; fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<usize>, D::Error> { d.deserialize_str(self) } }
impl<'de> Visitor<'de> for Name {
    type Value = Option<usize>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("a key") }
    fn visit_str<E: Error>(self, x: &str) -> Result<Option<usize>, E> { Ok(self.0.iter().position(|f| f.0 == x)) }
}
/// The first field of this name in an object. Nothing after it is read
struct First<'a> { name: &'static str, found: &'a mut Option<Value> }
impl<'de> DeserializeSeed<'de> for First<'_> { type Value = (); fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> { d.deserialize_map(self) } }
impl<'de> Visitor<'de> for First<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("an object") }
    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        while let Some(x) = m.next_key_seed(&Keep::One(self.name.len()))? {
            if x == self.name { *self.found = Some(m.next_value_seed(&Keep::One(200))?); return Err(Error::custom("enough")); }
            m.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }
}
/// Gives each element of a list to `take`, one after the other, until it says that this is enough. What is no list has none
struct Each<'a> { keep: &'static Keep, take: &'a mut dyn FnMut(Value) -> bool, enough: &'a mut bool }
impl<'de> DeserializeSeed<'de> for Each<'_> { type Value = (); fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> { d.deserialize_any(self) } }
impl<'de> Visitor<'de> for Each<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("a list") }
    fn visit_seq<A: SeqAccess<'de>>(self, mut l: A) -> Result<(), A::Error> {
        while let Some(x) = l.next_element_seed(self.keep)? { if (self.take)(x) { *self.enough = true; return Err(Error::custom("enough")); } }
        Ok(())
    }
}

/// An answer on its way
struct Coming { b: TcpStream, begin: Instant, first: Duration, end: Instant, seen: usize, most: usize, cut: bool, late: bool }
impl Read for Coming {
    fn read(&mut self, part: &mut [u8]) -> std::io::Result<usize> {
        // it has to begin in time, and then comes no slower than a node sends
        let until = self.end.min(self.begin + crate::p2p::time_to_send(self.seen, self.first));
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() { self.late = true; return Err(ErrorKind::TimedOut.into()); }
        self.b.set_read_timeout(Some(left))?;
        let n = self.b.read(part).inspect_err(|e| self.late |= matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock))?;
        self.seen += n;
        if self.seen > self.most { self.cut = true; return Err(ErrorKind::Other.into()); }
        Ok(n)
    }
}
/// The longest text that is needed is a mail. What is longer is read to its end, and only its beginning goes on to the parser: somebody else can have left it at an honest node
const TEXT_MOST: usize = 2 * crate::wallet::MAIL_ENVELOPE_MAX;
/// A node reads what it is given with serde_json, which refuses more than 128 brackets in each other. So nothing that others left there is this deep
const DEEP_MOST: usize = 1000;
/// The parser also holds a number until it ends. A node writes the numbers that it holds itself, and none of them has so many digits
const NUMBER_MOST: usize = 1000;
/// JSON on its way to the parser, which holds a text and a number until it ends, and a byte for each open bracket
struct Lean<'a, R> { r: R, text: bool, escaped: u8, long: usize, past: bool, deep: usize, over: &'a Cell<bool> }
impl<'a, R: Read> Lean<'a, R> { fn new(r: R, over: &'a Cell<bool>) -> Self { Lean { r, text: false, escaped: 0, long: 0, past: false, deep: 0, over } } }
impl<R: Read> Read for Lean<'_, R> {
    fn read(&mut self, part: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.r.read(part)?;
            let mut kept = 0;
            for i in 0..n {
                let c = part[i];
                if self.text {
                    let ends = self.escaped == 0 && c == b'"';
                    self.long += 1;
                    // not in the middle of a letter or of an escaped one
                    if self.long > TEXT_MOST + 1 && self.escaped == 0 && c & 0xC0 != 0x80 { self.past = true; }
                    self.escaped = match self.escaped { 0 => u8::from(c == b'\\'), 1 if c == b'u' => 4, x => x - 1 };
                    if ends { (self.text, self.past, self.long) = (false, false, 0); }
                    if self.past { continue; }
                } else {
                    match c {
                        b'"' => (self.text, self.long) = (true, 0),
                        b'[' | b'{' => (self.deep, self.long) = (self.deep + 1, 0),
                        b']' | b'}' => (self.deep, self.long) = (self.deep.saturating_sub(1), 0),
                        b',' | b':' | b' ' | b'\n' | b'\r' | b'\t' => self.long = 0,
                        _ => self.long += 1,
                    }
                    if self.deep > DEEP_MOST || !self.text && self.long > NUMBER_MOST { self.over.set(true); return Err(ErrorKind::Other.into()); }
                }
                part[kept] = c;
                kept += 1;
            }
            if kept > 0 || n == 0 { return Ok(kept); }
        }
    }
}
/// Requests that panic, for the trials: an entry, and how the path begins
#[cfg(test)]
pub static BREAKS: Mutex<Vec<(String, &'static str)>> = Mutex::new(Vec::new());
/// The ends of a request: the answer has to begin within `first`, and be there within `all`, and has so many bytes at most
#[derive(Clone, Copy)]
pub struct Ends { pub first: Duration, pub all: Duration, pub most: usize }
/// When the lookup of a name had its place, and where the name leads, or why nowhere (`NoName`, `Unknown`). None: no place or no thread was free, so nobody was asked
pub type Looked = Option<(Instant, Result<SocketAddr, No>)>;
/// The requests of a round, also of several at once. A name is looked up once in it
pub struct Asks { at: Mutex<HashMap<String, SocketAddr>>, /** the trials put others here */ pub look: fn(&str, Duration) -> Looked, pub tells: bool }
impl Default for Asks { fn default() -> Asks { Asks { at: Default::default(), look: look_up, tells: TELLS } } }
/// Is this entry given by a name, and not by a number?
pub fn by_name(url: &str) -> bool { url.strip_prefix("http://").is_some_and(|s| s.trim_end_matches('/').parse::<SocketAddr>().is_err()) }
impl Asks {
    /// Did the name of this entry lead to a public address in this round? One of this computer or of its own network can come from a file, without any name server
    pub fn leads_out(&self, url: &str) -> bool { by_name(url) && self.at.lock().unwrap().get(url).is_some_and(|a| !crate::node::private_address(&a.ip())) }
    /// Where the names led in the round before is forgotten
    pub fn anew(&self) { self.at.lock().unwrap().clear(); }
    /// a GET, or a POST with a body; the answer's status and the JSON that follows go to `read`
    fn ask<T>(&self, url: &str, path_: &str, body: Option<&Value>, ends: Ends, read: impl FnOnce(u16, Lean<&mut BufReader<&mut Coming>>) -> Option<T>) -> Result<T, No> {
        let over = Cell::new(false);
        self.bytes_of(url, path_, body, ends, |code_, r| read(code_, Lean::new(r, &over))).map_err(|no| if over.get() { No::Cut } else { no })
    }
    fn bytes_of<T>(&self, url: &str, path_: &str, body: Option<&Value>, ends: Ends, read: impl FnOnce(u16, &mut BufReader<&mut Coming>) -> Option<T>) -> Result<T, No> {
        #[cfg(test)]
        assert!(!BREAKS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(u, p)| u == url && path_.starts_with(p)), "a trial breaks this one");
        let server = url.strip_prefix("http://").ok_or(No::Bad)?.trim_end_matches('/');
        let known = self.at.lock().unwrap().get(url).copied();
        // the time of the request begins when somebody looks the name up: that places are rare is no matter of this entry
        let (begin, at) = match known { Some(a) => (Instant::now(), a), None => { let (begin, at) = (self.look)(server, ends.first).ok_or(No::Here)?; (begin, at?) } };
        self.at.lock().unwrap().insert(url.into(), at);
        let time = ends.first.saturating_sub(begin.elapsed()).max(Duration::from_millis(1));
        let mut b = TcpStream::connect_timeout(&at, time).map_err(|_| No::Silent)?;
        b.set_write_timeout(Some(time)).map_err(|_| No::Silent)?;
        let g = body.map(|g| g.to_string()).unwrap_or_default();
        b.write_all(format!("{} {} HTTP/1.0\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", if body.is_some() { "POST" } else { "GET" }, path_, server, g.len(), g).as_bytes()).map_err(|_| No::Silent)?;
        let mut c = Coming { b, begin: Instant::now(), first: ends.first, end: begin + ends.all, seen: 0, most: ends.most, cut: false, late: false };
        let answer = { let mut r = BufReader::with_capacity(16384, &mut c); head(&mut r).and_then(|code_| read(code_, &mut r)) };
        answer.ok_or(if c.cut || c.late && c.seen > 0 { No::Cut } else if c.seen == 0 { No::Silent } else { No::Bad })
    }
    /// What `keep` names of the JSON at this path
    pub fn get(&self, url: &str, path_: &str, ends: Ends, keep: &'static Keep) -> Result<Value, No> { self.ask(url, path_, None, ends, |code_, r| if (200..300).contains(&code_) { whole(r, keep) } else { None }) }
    /// POST; status and answer
    pub fn post(&self, url: &str, path_: &str, body: &Value, ends: Ends, keep: &'static Keep) -> Result<(u16, Value), No> { self.ask(url, path_, Some(body), ends, |code_, r| Some((code_, whole(r, keep)?))) }
    /// Is there an element in the list at this path that `take` wanted? The reading ends with it
    pub fn each(&self, url: &str, path_: &str, ends: Ends, keep: &'static Keep, mut take: impl FnMut(Value) -> bool) -> Result<bool, No> {
        self.ask(url, path_, None, ends, |code_, r| {
            if !(200..300).contains(&code_) { return None; }
            let (mut enough, mut d) = (false, serde_json::Deserializer::from_reader(r));
            let read = Each { keep, take: &mut take, enough: &mut enough }.deserialize(&mut d).and_then(|()| d.end());
            if enough { Some(true) } else { read.ok().map(|()| false) }
        })
    }
    /// One field of the object at this path, a text or a number: the reading ends with it, whatever comes after. null: there is none
    pub fn first(&self, url: &str, path_: &str, ends: Ends, name: &'static str) -> Result<Value, No> {
        self.ask(url, path_, None, ends, |code_, r| {
            if !(200..300).contains(&code_) { return None; }
            let mut found = None;
            let read = First { name, found: &mut found }.deserialize(&mut serde_json::Deserializer::from_reader(r));
            found.or(read.ok().map(|()| Value::Null))
        })
    }
    /// The bytes at this path
    pub fn bytes(&self, url: &str, path_: &str, ends: Ends) -> Result<Vec<u8>, No> { self.bytes_of(url, path_, None, ends, |code_, r| { let mut all = Vec::new(); (code_ == 200 && r.read_to_end(&mut all).is_ok()).then_some(all) }) }
}
fn whole(r: impl Read, keep: &Keep) -> Option<Value> {
    let mut d = serde_json::Deserializer::from_reader(r);
    let v = keep.deserialize(&mut d).ok()?;
    d.end().ok()?;
    Some(v)
}
/// the status, when all lines before the answer are read
fn head(r: &mut impl BufRead) -> Option<u16> {
    let (mut r, mut line, mut code_) = (r.take(16384), Vec::new(), None);
    loop {
        line.clear();
        r.read_until(b'\n', &mut line).ok()?;
        if !line.ends_with(b"\n") { return None; }
        if code_.is_none() { code_ = Some(String::from_utf8_lossy(&line).split_whitespace().nth(1)?.parse().ok()?); }
        else if line == b"\r\n" { return code_; }
    }
}
/// So many names are looked up at once at most, those included that nobody waits for any more. The unit of the server scripts counts on it (TasksMax)
const LOOKS: usize = 64;
/// A place among them, as long as it is there
struct Look(&'static AtomicUsize);
impl Drop for Look { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }
/// Where a name leads. The system asks for it as long as it likes, so somebody else waits for that. It waits for a place no longer than `time`, and has as long again once it has one
fn look_up(server: &str, time: Duration) -> Looked {
    static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);
    if let Ok(a) = server.parse() { return Some((Instant::now(), Ok(a))); }
    look_up_by(&UNDER_WAY, server, time, find, |work| std::thread::Builder::new().spawn(work).map(drop))
}
fn look_up_by(under_way: &'static AtomicUsize, server: &str, time: Duration, find: impl FnOnce(&str) -> Result<SocketAddr, No> + Send + 'static, start: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>) -> Looked {
    let end = Instant::now() + time;
    while under_way.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < LOOKS).then_some(n + 1)).is_err() {
        if Instant::now() >= end { return None; }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (place, begin) = (Look(under_way), Instant::now());
    let (say, hear) = std::sync::mpsc::channel();
    let server = server.to_string();
    start(Box::new(move || { let a = find(&server); drop(place); let _ = say.send(a); })).ok()?;
    Some((begin, hear.recv_timeout(time).unwrap_or(Err(No::Unknown))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn small(text: &str, keep: &'static Keep) -> Option<Value> { whole(text.as_bytes(), keep) }
    #[test]
    fn only_what_is_named_is_kept() {
        const K: Keep = Keep::Of(&[("a", Keep::One(3)), ("o", Keep::Of(&[("n", Keep::One(0))])), ("l", Keep::List(2, &Keep::One(1)))]);
        let is = |text: &str, v: Value| assert_eq!(small(text, &K), Some(v), "{text}");
        is(r#"{"x":[[{"a":1}]],"a":"abc","o":{"n":7,"a":1},"l":["x","y"]}"#, json!({ "a": "abc", "o": { "n": 7 }, "l": ["x", "y"] }));
        is(r#"{"a":"abcd","o":5,"l":["x","y","z",[]]}"#, json!({ "a": [], "o": 5, "l": null }));
        is(r#"{"a":{"n":1},"o":[1,2],"l":{"0":"x"}}"#, json!({ "a": [], "o": [], "l": null }));
        is(r#"{"a":null,"o":null,"l":"x"}"#, json!({ "a": null, "o": null, "l": null }));
        is(r#"{"a":1.5,"a":true,"\u0061":-1,"l":["xy"]}"#, json!({ "a": -1, "l": [[]] }));
        is("[1,2]", json!([]));
        for bad in ["", "{", "{\"a\":1}x", "{\"x\":[1,]}", "nothing"] { assert_eq!(small(bad, &K), None, "{bad}"); }
    }
    /// A server that says `first` and then `piece` again and again, with 100 ms before each
    fn node(first: &'static str, piece: &'static str, times: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let _ = s.read(&mut [0; 4096]);
            let _ = s.write_all(first.as_bytes());
            for _ in 0..times { std::thread::sleep(Duration::from_millis(100)); if s.write_all(piece.as_bytes()).is_err() { return; } }
        });
        url
    }
    /// Of a long text only the beginning is held, and more open brackets than a node can have are cut
    #[test]
    fn what_the_parser_holds_has_a_limit() {
        let over = |text: String| { let over = Cell::new(false); let v = whole(Lean::new(text.as_bytes(), &over), &Keep::Of(&[("a", Keep::One(TEXT_MOST))])); (v, over.get()) };
        let (long, deep) = ("x".repeat(TEXT_MOST), |n: usize| format!("{{\"b\":{}{}}}", "[".repeat(n), "]".repeat(n)));
        assert_eq!(over(format!("{{\"b\":[\"{long}\",\"{long}\"],\"a\":\"{long}\"}}")), (Some(json!({ "a": long })), false));
        assert_eq!(over(deep(DEEP_MOST - 1)), (Some(json!({})), false));
        // no end of a text: an escaped quotation mark. No bracket: one in a text
        assert_eq!(over(format!("{{\"b\":\"{}\",\"a\":1}}", "[".repeat(2 * DEEP_MOST))), (Some(json!({ "a": 1 })), false));
        assert_eq!(over(deep(DEEP_MOST)), (None, true));
        // a number, wherever one can stand. Many short ones are no long one, and digits in a text are none
        let digits = |n: usize| "1".repeat(n);
        for (before, after) in [("{\"a\":", "}"), ("{\"b\":[", "]}"), ("{\"b\":\"x\",\"a\":-", "}"), ("{\"b\":0.", "}")] {
            let sign = usize::from(before.ends_with('-')) + 2 * usize::from(before.ends_with('.'));
            assert!(!over(format!("{before}{}{after}", digits(NUMBER_MOST - sign))).1, "{before}");
            assert_eq!(over(format!("{before}{}{after}", digits(NUMBER_MOST + 1 - sign))), (None, true), "{before}");
        }
        for short in ["1,", "1 ,", "1\n,", "1\t,"] { assert_eq!(over(format!("{{\"b\":[{}1],\"a\":\"{}\"}}", short.repeat(NUMBER_MOST), digits(2 * NUMBER_MOST))), (Some(json!({ "a": digits(2 * NUMBER_MOST) })), false), "{short:?}"); }
        // white space alone ends a number too
        for space in [" ", "\n", "\r", "\t"] { let l = space.repeat(2 * NUMBER_MOST); assert_eq!(over(format!("{{\"b\":1{l},\"a\":{l}2{l}}}")), (Some(json!({ "a": 2 })), false), "{space:?}"); }
        // a longer text is no cut, whatever is in it, and what comes after it is there
        for x in ["x", "\\\"", "\\u0001", "\\\\", "\u{20ac}", "["] { assert_eq!(over(format!("{{\"b\":\"{0}\",\"{0}\":1,\"a\":\"y\"}}", x.repeat(TEXT_MOST))), (Some(json!({ "a": "y" })), false), "{x}"); }
    }
    fn thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> { std::thread::Builder::new().spawn(work).map(drop) }
    /// Names whose lookup hangs hold no more than their places. The next one waits for a place as long as its request may, and then nobody was asked. Its time begins when it has one
    #[test]
    fn lookups_that_hang_do_not_pile_up() {
        static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);
        static STARTED: AtomicUsize = AtomicUsize::new(0);
        static GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let hang = |_: &str| { STARTED.fetch_add(1, Ordering::SeqCst); while !GO.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(5)); } Err(No::NoName) };
        let ms = Duration::from_millis;
        for i in 0..LOOKS + 5 { assert_eq!(look_up_by(&UNDER_WAY, "x:1", ms(20), hang, thread).map(|x| x.1), if i < LOOKS { Some(Err(No::Unknown)) } else { None }, "{i}"); }
        assert_eq!(UNDER_WAY.load(Ordering::SeqCst), LOOKS);
        std::thread::scope(|s| {
            let begin = Instant::now();
            let next = s.spawn(|| look_up_by(&UNDER_WAY, "x:1", Duration::from_secs(60), |_| Ok("127.0.0.1:7".parse().unwrap()), thread));
            std::thread::sleep(ms(100));
            GO.store(true, Ordering::SeqCst);
            let (at, to) = next.join().unwrap().expect("it gets the first place that is free");
            assert!(to == Ok("127.0.0.1:7".parse().unwrap()) && at - begin >= ms(100), "{:?}", at - begin);
        });
        let begin = Instant::now();
        while UNDER_WAY.load(Ordering::SeqCst) > 0 { assert!(begin.elapsed().as_secs() < 60, "the places are given back"); std::thread::sleep(ms(5)); }
        assert_eq!(STARTED.load(Ordering::SeqCst), LOOKS, "all have run by now, and no other one was begun");
        // the system gives no thread: nobody was asked, and the place is free again
        assert_eq!(look_up_by(&UNDER_WAY, "x:1", ms(20), |_| panic!("nobody runs this"), |_| Err(ErrorKind::WouldBlock.into())), None);
        assert_eq!(UNDER_WAY.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn how_an_answer_ends() {
        let s = Duration::from_secs;
        let ends = |first: u64, all: u64| Ends { first: s(first), all: s(all), most: 1 << 20 };
        let timed = |f: &dyn Fn(&Asks) -> Result<bool, No>| { let begin = Instant::now(); (f(&Asks::default()), begin.elapsed()) };
        let line: &'static str = Box::leak(" ".repeat(3200).into_boxed_str());
        let get = |url: String, e: Ends| timed(&|a| a.get(&url, "/x", e, &Keep::One(9)).map(|_| true));
        // fast enough all the time, and never done
        let (r, took) = get(node("HTTP/1.1 200 OK\r\n\r\n", line, 150), ends(1, 2));
        assert!(r == Err(No::Cut) && took < s(8), "{r:?} {took:?}");
        // nothing at all, an end before the answer, and nobody there
        let (r, took) = get(node("", "", 100), ends(1, 20));
        assert!(r == Err(No::Silent) && took < s(8), "{r:?} {took:?}");
        assert_eq!(get(node("", "", 0), ends(5, 5)).0, Err(No::Silent));
        assert_eq!(get("http://127.0.0.1:1".into(), ends(5, 5)).0, Err(No::Silent));
        // a no, half an answer, and one that is none
        for x in ["HTTP/1.1 404 Not Found\r\n\r\n1", "HTTP/1.1 200 OK\r\n\r\n[1,", "HTTP/1.1 200 OK\r\n", "hello"] { assert_eq!(get(node(x, "", 0), ends(5, 5)).0, Err(No::Bad), "{x}"); }
        // what was looked for has come: the rest is not waited for
        let url = node("HTTP/1.1 200 OK\r\n\r\n[1,2,3,", "", 100);
        let (r, took) = timed(&|a| a.each(&url, "/x", ends(9, 9), &Keep::One(9), |x| x == 2));
        assert!(r == Ok(true) && took < s(5), "{r:?} {took:?}");
        let url = node("HTTP/1.1 200 OK\r\n\r\n{\"ad\":[1],\"adres\":\"x\",\"bakiye\":{", "", 100);
        let begin = Instant::now();
        assert!(Asks::default().first(&url, "/x", ends(9, 9), "adres") == Ok(json!("x")) && begin.elapsed() < s(5));
        let first = |x: &'static str| Asks::default().first(&node(x, "", 0), "/x", ends(5, 5), "adres");
        assert_eq!([first("HTTP/1.1 200 OK\r\n\r\n{\"ad\":1}"), first("HTTP/1.1 200 OK\r\n\r\n{\"adres\":[1]}"), first("HTTP/1.1 200 OK\r\n\r\n[1]"), first("HTTP/1.1 503 x\r\n\r\n{\"adres\":1}")], [Ok(Value::Null), Ok(json!([])), Err(No::Bad), Err(No::Bad)]);
        // a name is looked up within the time too
        assert_eq!(look_up("a-name.invalid:1", Duration::ZERO).map(|x| x.1), Some(Err(No::Unknown)));
        assert!(look_up("localhost:1", s(30)).is_some_and(|x| x.1.is_ok_and(|a| a.port() == 1)));
        assert_eq!(["http://a.example:1", "http://a.example:1/", "http://127.0.0.1:1/", "http://[::1]:1", "a.example:1"].map(by_name), [true, true, false, false, false]);
        // nobody was asked, and it waited long for its place: the first says nothing about the node, and the second takes none of its time
        let url = node("HTTP/1.1 200 OK\r\n\r\n1", "", 0);
        let mut a = Asks { look: |_, _| None, ..Default::default() };
        assert_eq!(a.get(&url, "/x", ends(5, 5), &Keep::One(9)), Err(No::Here));
        a.look = |s, time| { std::thread::sleep(time * 2); Some((Instant::now(), Ok(s.parse().unwrap()))) };
        assert_eq!(a.get(&url, "/x", ends(1, 1), &Keep::One(9)), Ok(json!(1)));
        // only a name that led to a public address shows that names can be looked up
        for (url, at, out) in [("http://a.example:1", "93.184.216.34:1", true), ("http://b.example:1", "10.0.0.7:1", false), ("http://localhost:1", "127.0.0.1:1", false), ("http://93.184.216.34:1", "93.184.216.34:1", false)] {
            a.at.lock().unwrap().insert(url.into(), at.parse().unwrap());
            assert_eq!(a.leads_out(url), out, "{url}");
        }
        assert!(!a.leads_out("http://c.example:1"));
    }
    /// What the system says of a name that is none. The error of a lookup that got no answer is another one, where the system tells
    #[test]
    fn what_is_certain_about_a_name() {
        #[cfg(target_os = "linux")]
        for (n, sure) in [(libc::EAI_NONAME, true), (-5, true), (libc::EAI_AGAIN, false), (libc::EAI_FAIL, false), (libc::EAI_SYSTEM, false)] {
            let text = unsafe { std::ffi::CStr::from_ptr(libc::gai_strerror(n)) }.to_string_lossy();
            assert_eq!(for_certain(&std::io::Error::other(format!("failed to lookup address information: {text}"))), sure, "{n} {text}");
        }
        // a name server that answers says it for certain on Linux only; a computer without one gives no certain word anywhere
        let said = find("a-name.invalid:1");
        assert!(if TELLS { matches!(said, Err(No::NoName | No::Unknown)) } else { said == Err(No::Unknown) }, "{said:?}");
    }
}
