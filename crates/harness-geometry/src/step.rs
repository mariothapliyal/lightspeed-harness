//! A reader for the exchange structure of STEP files (ISO 10303-21).
//!
//! It turns the DATA section into entities by number. It does not interpret
//! them; see [`crate::brep`] for that.

use std::collections::HashMap;

use harness_core::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Ref(u64),
    Str(String),
    Num(f64),
    Enum(String),
    List(Vec<Value>),
    /// A typed value such as `LENGTH_MEASURE(1.E-07)`.
    Typed(String, Vec<Value>),
    Unset,
    Derived,
}

/// One entity: usually a single record, or several for a complex entity
/// such as `( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )`.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub records: Vec<(String, Vec<Value>)>,
}

impl Entity {
    /// The record of a simple entity, or the named record of a complex one.
    pub fn record(&self, name: &str) -> Option<&[Value]> {
        self.records
            .iter()
            .find(|(record, _)| record == name)
            .map(|(_, args)| args.as_slice())
    }

    pub fn name(&self) -> &str {
        match self.records.as_slice() {
            [(name, _)] => name,
            _ => "",
        }
    }

    pub fn is_complex(&self) -> bool {
        self.records.len() > 1
    }
}

pub type Entities = HashMap<u64, Entity>;

/// The deepest nesting of lists the reader follows. Real files nest a few levels.
const MAX_NESTING: usize = 64;

pub fn parse(bytes: &[u8]) -> Result<Entities> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("the file is not text"))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut parser = Parser {
        chars: text.as_bytes(),
        at: 0,
        depth: 0,
    };
    parser.skip_space();
    if !parser.eat_word("ISO-10303-21;") {
        return Err(invalid("it does not start with ISO-10303-21;"));
    }
    parser.skip_to_data()?;
    let mut entities = HashMap::new();
    loop {
        parser.skip_space();
        if parser.eat_keyword("ENDSEC") {
            break;
        }
        if !parser.eat(b'#') {
            return Err(parser.error("expected an entity such as #12 = ..."));
        }
        let id = parser.integer()?;
        parser.skip_space();
        if !parser.eat(b'=') {
            return Err(parser.error("expected ="));
        }
        parser.skip_space();
        let records = if parser.eat(b'(') {
            let mut records = Vec::new();
            loop {
                parser.skip_space();
                if parser.eat(b')') {
                    break;
                }
                records.push(parser.record()?);
            }
            records
        } else {
            vec![parser.record()?]
        };
        parser.skip_space();
        if !parser.eat(b';') {
            return Err(parser.error("expected ;"));
        }
        if entities.insert(id, Entity { records }).is_some() {
            return Err(invalid(format!("entity #{id} is defined twice")));
        }
    }
    parser.skip_space();
    if !parser.eat(b';') {
        return Err(parser.error("expected ; after ENDSEC"));
    }
    parser.skip_space();
    if !parser.eat_word("END-ISO-10303-21;") {
        return Err(invalid(
            "it has no END-ISO-10303-21; after its data, so it may be cut short",
        ));
    }
    Ok(entities)
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::invalid("STEP file", reason)
}

struct Parser<'a> {
    chars: &'a [u8],
    at: usize,
    /// How many lists the reader is inside, so deep nesting is refused
    /// before it overflows the stack.
    depth: usize,
}

impl Parser<'_> {
    fn error(&self, reason: &str) -> Error {
        invalid(format!("{reason} at byte {}", self.at))
    }

    fn peek(&self) -> Option<u8> {
        self.chars.get(self.at).copied()
    }

    /// The input from the reader's position on; empty at or past the end.
    fn rest(&self) -> &[u8] {
        self.chars.get(self.at..).unwrap_or_default()
    }

    /// The bytes from `start` to the reader's position.
    fn since(&self, start: usize) -> &[u8] {
        self.chars.get(start..self.at).unwrap_or_default()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn eat_word(&mut self, word: &str) -> bool {
        if self.rest().starts_with(word.as_bytes()) {
            self.at += word.len();
            true
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, word: &str) -> bool {
        let Some(rest) = self.chars.get(self.at..) else {
            return false;
        };
        if !rest.starts_with(word.as_bytes()) {
            return false;
        }
        let next = rest.get(word.len()).copied();
        if next.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
            return false;
        }
        self.at += word.len();
        true
    }

    fn skip_space(&mut self) {
        loop {
            while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                self.at += 1;
            }
            if self
                .chars
                .get(self.at..)
                .is_some_and(|rest| rest.starts_with(b"/*"))
            {
                let after_open = self.at + 2;
                match self
                    .chars
                    .get(after_open..)
                    .and_then(|rest| rest.windows(2).position(|w| w == b"*/"))
                {
                    Some(end) => self.at = after_open + end + 2,
                    None => self.at = self.chars.len(),
                }
            } else {
                return;
            }
        }
    }

    /// Scans past the HEADER (or any pre-DATA sections) while properly skipping
    /// STEP strings, binary literals, and comments so `DATA;` inside them is ignored.
    fn skip_to_data(&mut self) -> Result<()> {
        loop {
            self.skip_space();
            let Some(byte) = self.peek() else {
                return Err(invalid("it has no DATA section"));
            };
            if self.eat_keyword("DATA") {
                self.skip_space();
                if self.eat(b';') {
                    return Ok(());
                }
                if self.peek() == Some(b'(') {
                    let _ = self.list()?;
                    self.skip_space();
                    if self.eat(b';') {
                        return Ok(());
                    }
                }
                return Err(self.error("expected ; after DATA"));
            }
            match byte {
                b'\'' => {
                    self.skip_string()?;
                }
                b'"' => {
                    self.skip_binary()?;
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    while self
                        .peek()
                        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    {
                        self.at += 1;
                    }
                }
                _ => {
                    self.at += 1;
                }
            }
        }
    }

    fn skip_string(&mut self) -> Result<String> {
        self.at += 1;
        let mut bytes = Vec::new();
        loop {
            match self.peek() {
                None => return Err(self.error("unterminated string")),
                Some(b'\'') if self.chars.get(self.at + 1) == Some(&b'\'') => {
                    bytes.push(b'\'');
                    self.at += 2;
                }
                Some(b'\'') => {
                    self.at += 1;
                    break;
                }
                Some(c) => {
                    bytes.push(c);
                    self.at += 1;
                }
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn skip_binary(&mut self) -> Result<()> {
        self.at += 1;
        while self.peek().is_some_and(|c| c != b'"') {
            self.at += 1;
        }
        if !self.eat(b'"') {
            return Err(self.error("unterminated binary literal"));
        }
        Ok(())
    }

    fn integer(&mut self) -> Result<u64> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        std::str::from_utf8(self.since(start))
            .ok()
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(|| self.error("expected a number"))
    }

    fn keyword(&mut self) -> Result<String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            self.at += 1;
        }
        if start == self.at {
            return Err(self.error("expected a name"));
        }
        Ok(String::from_utf8_lossy(self.since(start)).into_owned())
    }

    fn record(&mut self) -> Result<(String, Vec<Value>)> {
        self.skip_space();
        let name = self.keyword()?;
        self.skip_space();
        let args = self.list()?;
        Ok((name, args))
    }

    fn list(&mut self) -> Result<Vec<Value>> {
        if self.depth >= MAX_NESTING {
            return Err(self.error("nesting depth exceeds limit"));
        }
        if !self.eat(b'(') {
            return Err(self.error("expected ("));
        }
        self.depth += 1;
        let result = self.list_items();
        self.depth -= 1;
        result
    }

    fn list_items(&mut self) -> Result<Vec<Value>> {
        let mut values = Vec::new();
        loop {
            self.skip_space();
            if self.eat(b')') {
                return Ok(values);
            }
            values.push(self.value()?);
            self.skip_space();
            if !self.eat(b',') {
                self.skip_space();
                if self.eat(b')') {
                    return Ok(values);
                }
                return Err(self.error("expected , or )"));
            }
        }
    }

    fn value(&mut self) -> Result<Value> {
        match self.peek() {
            Some(b'#') => {
                self.at += 1;
                Ok(Value::Ref(self.integer()?))
            }
            Some(b'\'') => Ok(Value::Str(self.skip_string()?)),
            Some(b'.')
                if self
                    .chars
                    .get(self.at + 1)
                    .is_some_and(u8::is_ascii_alphabetic) =>
            {
                self.at += 1;
                let name = self.keyword()?;
                if !self.eat(b'.') {
                    return Err(self.error("unterminated enumeration"));
                }
                Ok(Value::Enum(name))
            }
            Some(b'(') => Ok(Value::List(self.list()?)),
            Some(b'$') => {
                self.at += 1;
                Ok(Value::Unset)
            }
            Some(b'*') => {
                self.at += 1;
                Ok(Value::Derived)
            }
            Some(b'"') => {
                // Binary values are not used by the shapes read here.
                self.skip_binary()?;
                Ok(Value::Unset)
            }
            Some(c) if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.') => {
                let start = self.at;
                self.at += 1;
                while self.peek().is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, b'.' | b'E' | b'e' | b'-' | b'+')
                }) {
                    self.at += 1;
                }
                std::str::from_utf8(self.since(start))
                    .ok()
                    .and_then(|text| text.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .map(Value::Num)
                    .ok_or_else(|| self.error("expected a number"))
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let name = self.keyword()?;
                self.skip_space();
                Ok(Value::Typed(name, self.list()?))
            }
            _ => Err(self.error("unexpected character")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_simple_and_complex_entities() {
        let text = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = CARTESIAN_POINT('it''s',(0.,-1.5,2.E+01));\n#2 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );\n/* note */ #3 = UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#2,'a',$);\nENDSEC;\nEND-ISO-10303-21;\n";
        let entities = parse(text.as_bytes()).unwrap();
        assert_eq!(
            entities[&1].record("CARTESIAN_POINT").unwrap(),
            &[
                Value::Str("it's".into()),
                Value::List(vec![Value::Num(0.0), Value::Num(-1.5), Value::Num(20.0)])
            ]
        );
        assert!(entities[&2].is_complex());
        assert_eq!(
            entities[&2].record("SI_UNIT").unwrap(),
            &[Value::Enum("MILLI".into()), Value::Enum("METRE".into())]
        );
        assert_eq!(
            entities[&3]
                .record("UNCERTAINTY_MEASURE_WITH_UNIT")
                .unwrap()[0],
            Value::Typed("LENGTH_MEASURE".into(), vec![Value::Num(1e-7)])
        );
    }

    #[test]
    fn refuses_what_is_not_step() {
        assert!(parse(b"solid x\nendsolid x\n").is_err());
        assert!(parse(b"ISO-10303-21;\nDATA;\n#1 = POINT((0.,0.);\nENDSEC;\n").is_err());
        assert!(parse(b"ISO-10303-21;\nDATA;\n#1 = A();\n#1 = B();\nENDSEC;\n").is_err());
        let whole =
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = A();\nENDSEC;\nEND-ISO-10303-21;\n";
        assert!(parse(whole.as_bytes()).is_ok());
        let cut = whole.trim_end().strip_suffix("END-ISO-10303-21;").unwrap();
        assert!(parse(cut.as_bytes()).is_err());
        let signed = format!("{whole}SIGNATURE;\nabc\nEND-SIGNATURE;\n");
        assert!(parse(signed.as_bytes()).is_ok());
        let commented = format!("{cut}/* END-ISO-10303-21; */\n");
        assert!(parse(commented.as_bytes()).is_err());
    }

    /// Every token kind the reader has, each cut short at every byte: the
    /// reader refuses, never panics.
    #[test]
    fn input_cut_short_inside_any_token_is_refused_without_a_panic() {
        let whole = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n/* note */ #1 = CARTESIAN_POINT('it''s',(0.,-1.5,2.E+01),\"0FF\",.MILLI.,$,*,#2,LENGTH_MEASURE(1.E-07));\n#2 = ( LENGTH_UNIT() NAMED_UNIT(*) );\nENDSEC;\nEND-ISO-10303-21;\n";
        assert!(parse(whole.as_bytes()).is_ok());
        let data = whole.find("DATA;").unwrap() + 5;
        for end in data..whole.len() - 1 {
            let cut = &whole[..end];
            assert!(parse(cut.as_bytes()).is_err(), "accepted {cut:?}");
        }
        // The examples from the review: an unterminated binary value, and
        // input that ends inside a comment, a word and a string.
        for cut in [
            "ISO-10303-21;\nDATA;\n#1=A(\"",
            "ISO-10303-21;\nDATA;\n#1=A(\"0F",
            "ISO-10303-21;\nDATA;\n/*",
            "ISO-10303-21;\nDATA;\nENDS",
            "ISO-10303-21;\nDATA;\n#1=A('x",
            "ISO-10303-21;\nDATA;\n#1=A(.X",
        ] {
            assert!(parse(cut.as_bytes()).is_err(), "accepted {cut:?}");
        }
    }

    #[test]
    fn lists_nested_too_deep_are_refused_without_overflowing_the_stack() {
        let deep = format!(
            "ISO-10303-21;\nDATA;\n#1=A({}{});\nENDSEC;\nEND-ISO-10303-21;\n",
            "(".repeat(100_000),
            ")".repeat(100_000)
        );
        assert!(parse(deep.as_bytes()).is_err());
    }

    #[test]
    fn unterminated_binary_literal_returns_error_without_panicking() {
        let payload = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = FOO(\"unterminated";
        assert!(parse(payload).is_err());
    }

    #[test]
    fn deeply_nested_lists_are_refused_without_overflowing_the_stack() {
        let open = "(".repeat(200);
        let close = ")".repeat(200);
        let payload = format!(
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = A({open}1{close});\nENDSEC;\nEND-ISO-10303-21;\n"
        );
        assert!(parse(payload.as_bytes()).is_err());
    }

    #[test]
    fn slash_star_slash_comment_and_data_in_header_and_endsec_semicolon() {
        // /*/ must not close itself; comment ends at the real */.
        let comment = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n/*/ still comment */ #1 = A();\nENDSEC;\nEND-ISO-10303-21;\n";
        assert_eq!(parse(comment.as_bytes()).unwrap().len(), 1);

        // DATA; inside a header string or comment must not hijack the DATA section.
        let header_data = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('contains DATA;'),'2;1');\n/* DATA; */\nENDSEC;\nDATA;\n#1 = A();\nENDSEC;\nEND-ISO-10303-21;\n";
        assert_eq!(parse(header_data.as_bytes()).unwrap().len(), 1);

        // Missing semicolon after ENDSEC must be rejected.
        let missing_semi =
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = A();\nENDSEC\nEND-ISO-10303-21;\n";
        assert!(parse(missing_semi.as_bytes()).is_err());
    }
}
