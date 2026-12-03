//! PHP-compatible JSON options for projects migrating existing HTTP contracts.

use std::fmt::{self, Write as _};
use std::ops::{BitOr, BitOrAssign};

use serde::{Serialize, Serializer};
use serde_content::{Data, Number, Value};

/// A mask using the same bits as PHP's JSON encoding options.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Options(u32);

impl Options {
    pub const HEX_TAG: Self = Self(1);
    pub const HEX_AMP: Self = Self(2);
    pub const HEX_APOS: Self = Self(4);
    pub const HEX_QUOT: Self = Self(8);
    pub const FORCE_OBJECT: Self = Self(16);
    pub const NUMERIC_CHECK: Self = Self(32);
    pub const UNESCAPED_SLASHES: Self = Self(64);
    pub const PRETTY_PRINT: Self = Self(128);
    pub const UNESCAPED_UNICODE: Self = Self(256);
    pub const PARTIAL_OUTPUT_ON_ERROR: Self = Self(512);
    pub const PRESERVE_ZERO_FRACTION: Self = Self(1024);
    pub const UNESCAPED_LINE_TERMINATORS: Self = Self(2048);
    pub const INVALID_UTF8_IGNORE: Self = Self(1 << 20);
    pub const INVALID_UTF8_SUBSTITUTE: Self = Self(1 << 21);
    pub const THROW_ON_ERROR: Self = Self(1 << 22);

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for Options {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for Options {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// PHP JSON error codes that apply to encoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ErrorCode {
    Depth = 1,
    Utf8 = 5,
    Recursion = 6,
    NonFinite = 7,
    Unsupported = 8,
}

/// An encoding failure and the exception mode selected by the PHP options.
#[derive(Debug, Eq, PartialEq)]
pub struct EncodeError {
    pub code: ErrorCode,
    pub throws: bool,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.code {
            ErrorCode::Depth => "Maximum stack depth exceeded",
            ErrorCode::Utf8 => "Malformed UTF-8 characters, possibly incorrectly encoded",
            ErrorCode::Recursion => "Recursion detected",
            ErrorCode::NonFinite => "Inf and NaN cannot be JSON encoded",
            ErrorCode::Unsupported => "Type is not supported",
        })
    }
}

impl std::error::Error for EncodeError {}

/// Encoded bytes and the PHP last error set by partial output.
#[derive(Debug, Eq, PartialEq)]
pub struct Encoded {
    pub json: String,
    pub last_error: Option<ErrorCode>,
}

const RECURSION: &str = "lucid_rust::php_json::RecursiveValue";
const UNSUPPORTED: &str = "lucid_rust::php_json::UnsupportedValue";

/// Raw PHP string data, which can contain bytes that are not UTF-8.
pub struct RawString<'a>(pub &'a [u8]);

impl Serialize for RawString<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

/// A recursive reference originating in a PHP data structure.
pub struct RecursiveValue;

impl Serialize for RecursiveValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit_struct(RECURSION)
    }
}

/// A PHP resource or other value that cannot be JSON encoded.
pub struct UnsupportedValue;

impl Serialize for UnsupportedValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit_struct(UNSUPPORTED)
    }
}

/// Encode using PHP's default depth and the supplied option mask.
pub fn encode(value: &impl Serialize, options: Options) -> Result<Encoded, EncodeError> {
    let mut encoder = Encoder {
        output: String::new(),
        options,
        last_error: None,
    };
    match serde_content::Serializer::new().serialize(value) {
        Ok(value) => encoder.value(&value, 0)?,
        Err(_) => encoder.invalid(ErrorCode::Unsupported, "null")?,
    }
    Ok(Encoded {
        json: encoder.output,
        last_error: encoder.last_error,
    })
}

struct Encoder {
    output: String,
    options: Options,
    last_error: Option<ErrorCode>,
}

impl Encoder {
    fn value(&mut self, value: &Value<'_>, depth: usize) -> Result<(), EncodeError> {
        match value {
            Value::Unit | Value::Option(None) => self.output.push_str("null"),
            Value::Option(Some(value)) => self.value(value, depth)?,
            Value::Bool(value) => self.output.push_str(if *value { "true" } else { "false" }),
            Value::Number(number) => self.number(*number)?,
            Value::Char(value) => self.text(value.encode_utf8(&mut [0; 4]))?,
            Value::String(value) => self.text(value)?,
            Value::Bytes(value) => self.bytes(value, false)?,
            Value::Seq(values) | Value::Tuple(values) => self.array(values, depth)?,
            Value::Map(entries) => self.map(entries, depth)?,
            Value::Struct(value) => match value.name.as_ref() {
                RECURSION => self.invalid(ErrorCode::Recursion, "null")?,
                UNSUPPORTED => self.invalid(ErrorCode::Unsupported, "null")?,
                _ => self.data(&value.data, depth)?,
            },
            Value::Enum(value) => {
                if matches!(value.data, Data::Unit) {
                    self.text(&value.variant)?;
                } else {
                    self.collection(1, true, depth, |this, _| {
                        this.key(&value.variant);
                        this.data(&value.data, depth + 1)
                    })?;
                }
            }
        }
        Ok(())
    }

    fn data(&mut self, data: &Data<'_>, depth: usize) -> Result<(), EncodeError> {
        match data {
            Data::Unit => {
                self.output.push_str("null");
                Ok(())
            }
            Data::NewType { value } => self.value(value, depth),
            Data::Tuple { values } => self.array(values, depth),
            Data::Struct { fields } => self.collection(fields.len(), true, depth, |this, index| {
                let (name, value) = &fields[index];
                this.key(name);
                this.value(value, depth + 1)
            }),
        }
    }

    fn array(&mut self, values: &[Value<'_>], depth: usize) -> Result<(), EncodeError> {
        let object = self.options.contains(Options::FORCE_OBJECT);
        self.collection(values.len(), object, depth, |this, index| {
            if object {
                this.key(&index.to_string());
            }
            this.value(&values[index], depth + 1)
        })
    }

    fn map(&mut self, entries: &[(Value<'_>, Value<'_>)], depth: usize) -> Result<(), EncodeError> {
        let list = !entries.is_empty() && entries.iter().enumerate().all(|(index, (key, _))| {
            matches!(key, Value::Number(number) if integer(*number).is_some_and(|value| value == index.to_string()))
        });
        let object = !list || self.options.contains(Options::FORCE_OBJECT);
        self.collection(entries.len(), object, depth, |this, index| {
            let (name, value) = &entries[index];
            if object {
                match name {
                    Value::String(name) => this.key(name),
                    Value::Char(name) => this.key(name.encode_utf8(&mut [0; 4])),
                    Value::Bytes(name) => {
                        this.bytes(name, true)?;
                        this.colon();
                    }
                    Value::Number(number) if let Some(name) = integer(*number) => this.key(&name),
                    _ => {
                        this.invalid(ErrorCode::Unsupported, "\"\"")?;
                        this.colon();
                    }
                }
            }
            this.value(value, depth + 1)
        })
    }

    fn collection(
        &mut self,
        count: usize,
        object: bool,
        depth: usize,
        mut item: impl FnMut(&mut Self, usize) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        let too_deep = depth >= 512;
        if too_deep && !self.options.contains(Options::PARTIAL_OUTPUT_ON_ERROR) {
            return self.invalid(ErrorCode::Depth, "null");
        }

        let (open, close) = if object { ('{', '}') } else { ('[', ']') };
        self.output.push(open);
        for index in 0..count {
            if index > 0 {
                self.output.push(',');
            }
            self.indent(depth + 1);
            item(self, index)?;
        }
        if count > 0 {
            self.indent(depth);
        }
        self.output.push(close);
        if too_deep {
            self.last_error = Some(ErrorCode::Depth);
        }
        Ok(())
    }

    fn indent(&mut self, depth: usize) {
        if self.options.contains(Options::PRETTY_PRINT) {
            self.output.push('\n');
            self.output.extend(std::iter::repeat_n(' ', depth * 4));
        }
    }

    fn colon(&mut self) {
        self.output.push(':');
        if self.options.contains(Options::PRETTY_PRINT) {
            self.output.push(' ');
        }
    }

    fn key(&mut self, key: &str) {
        self.quoted(key);
        self.colon();
    }

    fn invalid(&mut self, code: ErrorCode, replacement: &str) -> Result<(), EncodeError> {
        let partial = self.options.contains(Options::PARTIAL_OUTPUT_ON_ERROR);
        if partial {
            self.last_error = Some(code);
            self.output.push_str(replacement);
            return Ok(());
        }
        Err(EncodeError {
            code,
            throws: self.options.contains(Options::THROW_ON_ERROR),
        })
    }

    fn number(&mut self, number: Number) -> Result<(), EncodeError> {
        match number {
            Number::F32(value) => self.float(f64::from(value)),
            Number::F64(value) => self.float(value),
            value => {
                if let Some(number) = integer(value) {
                    self.output.push_str(&number);
                    Ok(())
                } else {
                    self.invalid(ErrorCode::Unsupported, "null")
                }
            }
        }
    }

    fn float(&mut self, value: f64) -> Result<(), EncodeError> {
        if !value.is_finite() {
            return self.invalid(ErrorCode::NonFinite, "0");
        }
        let scientific = format!("{value:e}");
        let (mantissa, exponent) = scientific.split_once('e').unwrap();
        let exponent: i16 = exponent.parse().unwrap();
        if !(-4..=16).contains(&exponent) {
            self.output.push_str(mantissa);
            if !mantissa.contains('.') {
                self.output.push_str(".0");
            }
            write!(self.output, "e{exponent:+}").unwrap();
        } else {
            let fixed = value.to_string();
            self.output.push_str(&fixed);
            if self.options.contains(Options::PRESERVE_ZERO_FRACTION) && !fixed.contains('.') {
                self.output.push_str(".0");
            }
        }
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), EncodeError> {
        if self.options.contains(Options::NUMERIC_CHECK) {
            let number = text.trim_matches([' ', '\n', '\r', '\t', '\u{000b}', '\u{000c}']);
            if let Ok(integer) = number.parse::<i64>() {
                write!(self.output, "{integer}").unwrap();
                return Ok(());
            }
            if let Ok(number) = number.parse::<f64>()
                && number.is_finite()
            {
                return self.float(number);
            }
        }
        self.quoted(text);
        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8], key: bool) -> Result<(), EncodeError> {
        if let Ok(text) = std::str::from_utf8(bytes) {
            if key {
                self.quoted(text);
                return Ok(());
            }
            return self.text(text);
        }
        let ignore = self.options.contains(Options::INVALID_UTF8_IGNORE);
        let substitute = self.options.contains(Options::INVALID_UTF8_SUBSTITUTE);
        if !ignore && !substitute {
            return self.invalid(ErrorCode::Utf8, if key { "\"\"" } else { "null" });
        }
        let mut rest = bytes;
        self.output.push('"');
        while let Err(error) = std::str::from_utf8(rest) {
            let (valid, invalid) = rest.split_at(error.valid_up_to());
            self.escape(std::str::from_utf8(valid).unwrap());
            if !ignore {
                self.escape("\u{fffd}");
            }
            rest = &invalid[invalid_sequence_length(invalid)..];
        }
        self.escape(std::str::from_utf8(rest).unwrap());
        self.output.push('"');
        Ok(())
    }

    fn quoted(&mut self, text: &str) {
        self.output.push('"');
        self.escape(text);
        self.output.push('"');
    }

    fn escape(&mut self, text: &str) {
        let options = self.options;
        for character in text.chars() {
            let escaped = match character {
                '<' if options.contains(Options::HEX_TAG) => "\\u003C",
                '>' if options.contains(Options::HEX_TAG) => "\\u003E",
                '&' if options.contains(Options::HEX_AMP) => "\\u0026",
                '\'' if options.contains(Options::HEX_APOS) => "\\u0027",
                '"' if options.contains(Options::HEX_QUOT) => "\\u0022",
                '"' => "\\\"",
                '\\' => "\\\\",
                '/' if !options.contains(Options::UNESCAPED_SLASHES) => "\\/",
                '\u{0008}' => "\\b",
                '\u{000c}' => "\\f",
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                character if escapes_as_unicode(character, options) => {
                    for unit in character.encode_utf16(&mut [0; 2]) {
                        write!(self.output, "\\u{unit:04x}").unwrap();
                    }
                    continue;
                }
                character => {
                    self.output.push(character);
                    continue;
                }
            };
            self.output.push_str(escaped);
        }
    }
}

fn escapes_as_unicode(character: char, options: Options) -> bool {
    character <= '\u{001f}'
        || !character.is_ascii()
            && (!options.contains(Options::UNESCAPED_UNICODE)
                || matches!(character, '\u{2028}' | '\u{2029}')
                    && !options.contains(Options::UNESCAPED_LINE_TERMINATORS))
}

fn invalid_sequence_length(bytes: &[u8]) -> usize {
    let length = match bytes[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    };
    1 + bytes[1..]
        .iter()
        .take(length - 1)
        .take_while(|byte| matches!(byte, 0x80..=0xbf))
        .count()
}

fn integer(number: Number) -> Option<String> {
    Some(match number {
        Number::I8(value) => value.to_string(),
        Number::U8(value) => value.to_string(),
        Number::I16(value) => value.to_string(),
        Number::U16(value) => value.to_string(),
        Number::I32(value) => value.to_string(),
        Number::U32(value) => value.to_string(),
        Number::I64(value) => value.to_string(),
        Number::U64(value) => value.to_string(),
        Number::I128(value) => value.to_string(),
        Number::U128(value) => value.to_string(),
        _ => return None,
    })
}
