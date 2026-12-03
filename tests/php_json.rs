#![cfg(feature = "laravel")]

use lucid_rust::php_json::{ErrorCode, Options, RawString, RecursiveValue, UnsupportedValue, encode};

#[test]
fn encodes_with_php_flags_and_error_precedence() {
    let html = "<>&\"'/🙂\u{2028}\u{2029}";
    assert_eq!(
        encode(&html, Options::default()).unwrap().json,
        r#""<>&\"'\/\ud83d\ude42\u2028\u2029""#
    );
    let escaped = Options::HEX_TAG | Options::HEX_AMP | Options::HEX_APOS | Options::HEX_QUOT;
    assert_eq!(
        encode(&html, escaped).unwrap().json,
        r#""\u003C\u003E\u0026\u0022\u0027\/\ud83d\ude42\u2028\u2029""#
    );
    let plain = Options::UNESCAPED_UNICODE | Options::UNESCAPED_SLASHES | Options::UNESCAPED_LINE_TERMINATORS;
    assert_eq!(encode(&html, plain).unwrap().json, "\"<>&\\\"'/🙂\u{2028}\u{2029}\"");
    assert_eq!(
        encode(
            &["1E3", "001", " 2.0 ", "1e999"],
            Options::NUMERIC_CHECK | Options::PRESERVE_ZERO_FRACTION
        )
        .unwrap()
        .json,
        r#"[1000.0,1,2.0,"1e999"]"#,
    );
    assert_eq!(
        encode(&[1, 2], Options::FORCE_OBJECT | Options::PRETTY_PRINT)
            .unwrap()
            .json,
        "{\n    \"0\": 1,\n    \"1\": 2\n}",
    );
    let raw = RawString(b"a\xe0\x80\x80z");
    assert_eq!(
        encode(&raw, Options::INVALID_UTF8_SUBSTITUTE).unwrap().json,
        r#""a\ufffdz""#
    );
    assert_eq!(
        encode(&raw, Options::INVALID_UTF8_IGNORE | Options::INVALID_UTF8_SUBSTITUTE)
            .unwrap()
            .json,
        r#""az""#
    );
    let partial = Options::PARTIAL_OUTPUT_ON_ERROR | Options::THROW_ON_ERROR;
    let encoded = encode(&(RecursiveValue, UnsupportedValue, f64::INFINITY), partial).unwrap();
    assert_eq!(encoded.json, "[null,null,0]");
    assert_eq!(encoded.last_error, Some(ErrorCode::NonFinite));
    let error = encode(&f64::NAN, Options::THROW_ON_ERROR).unwrap_err();
    assert_eq!(error.code, ErrorCode::NonFinite);
    assert!(error.throws);
}

#[test]
fn matches_php_oracle_when_configured() {
    let Some(php) = std::env::var_os("LUCID_PHP") else {
        return;
    };
    let output = std::process::Command::new(php)
        .args(["-r", PHP_ORACLE])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let rows: Vec<OracleCase> = serde_json::from_slice(&output.stdout).unwrap();
    for row in rows {
        let options = Options::from_bits(row.mask);
        let result = match row.case.as_str() {
            "normal" => encode(&normal(), options),
            "invalid" => encode(&RawString(b"a\xe0\x80\x80z"), options),
            "invalid_key" => encode(&RawKey, options),
            "nonfinite" => encode(&[1.0, f64::NAN, f64::INFINITY], options),
            "resource" => encode(&(1, UnsupportedValue), options),
            "recursion" => encode(&[RecursiveValue], options),
            _ => unreachable!(),
        };
        match result {
            Ok(result) => {
                assert_eq!(Some(result.json), row.body, "{} mask {}", row.case, row.mask);
                assert_eq!(result.last_error.map_or(0, |error| error as u8), row.error);
            }
            Err(error) => {
                assert_eq!(row.body, None, "{} mask {}", row.case, row.mask);
                assert_eq!(error.code as u8, row.error);
                assert_eq!(error.throws, row.throws);
            }
        }
    }
}

struct RawKey;

impl serde::Serialize for RawKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(&RawString(b" bad\xff "), &7)?;
        map.end()
    }
}

#[derive(serde::Deserialize)]
struct OracleCase {
    case: String,
    mask: u32,
    body: Option<String>,
    error: u8,
    throws: bool,
}

#[derive(serde::Serialize)]
struct NormalCase {
    html: &'static str,
    numbers: [&'static str; 8],
    fractions: [f64; 6],
    empty: [u8; 0],
}

fn normal() -> NormalCase {
    NormalCase {
        html: "<>&\"'/🙂\u{2028}\u{2029}\x0b",
        numbers: ["1E3", "001", "+3", " 2.0 ", "1e999", "-0.0", "0x10", ".5"],
        fractions: [1.0, -0.0, 1e16, 1e17, 1e-4, 1e-5],
        empty: [],
    }
}

const PHP_ORACLE: &str = r#"
$fixture = [
    'normal' => [
        'html' => "<>&\"'/🙂\u{2028}\u{2029}\x0b",
        'numbers' => ["1E3", "001", "+3", " 2.0 ", "1e999", "-0.0", "0x10", ".5"],
        'fractions' => [1.0, -0.0, 1e16, 1e17, 1e-4, 1e-5],
        'empty' => [],
    ],
    'invalid' => "a\xe0\x80\x80z",
    'invalid_key' => [" bad\xff " => 7],
    'nonfinite' => [1.0, NAN, INF],
    'resource' => [1, fopen('php://memory', 'r')],
];
$recursion = [];
$recursion[] = &$recursion;
$fixture['recursion'] = &$recursion;
$masks = [0, 1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 1048576, 2097152, 4194304,
    15, 16 | 128, 32 | 1024, 64 | 256 | 2048, 512 | 4194304, 1048576 | 2097152];
$rows = [];
foreach ($fixture as $case => $value) {
    foreach ($masks as $mask) {
        json_decode('[]');
        try {
            $body = json_encode($value, $mask);
            $rows[] = ['case' => $case, 'mask' => $mask, 'body' => $body === false ? null : $body,
                'error' => json_last_error(), 'throws' => false];
        } catch (JsonException $error) {
            $rows[] = ['case' => $case, 'mask' => $mask, 'body' => null,
                'error' => $error->getCode(), 'throws' => true];
        }
    }
}
echo json_encode($rows, JSON_THROW_ON_ERROR);
"#;
