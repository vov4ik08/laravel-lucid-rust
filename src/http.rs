//! Reusable HTTP response jobs for Laravel handlers and features.

use laravel::http::{HeaderMap, HeaderValue, IntoResponse, Response, StatusCode, header};
use laravel::view::{IntoViewData, View, view};
use serde::Serialize;
use serde_json::Value;

use crate::php_json::{self, EncodeError, ErrorCode, Options};
use crate::{Job, Unit};

/// Choose the JSON encoding used by an HTTP response job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonEncoding {
    Compact,
    Pretty,
    Php(Options),
}

impl Default for JsonEncoding {
    fn default() -> Self {
        Self::Php(Options::default())
    }
}

/// Respond with a JSON envelope containing data and status.
pub struct RespondWithJson<T> {
    pub data: T,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub encoding: JsonEncoding,
}

impl<T> RespondWithJson<T> {
    pub fn new(data: T) -> Self {
        Self {
            data,
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            encoding: JsonEncoding::default(),
        }
    }
}

impl<T: Serialize + Send> Unit for RespondWithJson<T> {
    type Kind = Job;
    type Output = Response;

    async fn handle(self) -> Response {
        #[derive(Serialize)]
        struct Envelope<T> {
            data: T,
            status: u16,
        }

        encode(
            self.status,
            self.headers,
            self.encoding,
            &Envelope {
                data: self.data,
                status: self.status.as_u16(),
            },
        )
    }
}

/// Respond with a JSON envelope containing a status, error code, and message.
pub struct RespondWithJsonError {
    pub code: Value,
    pub message: String,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub encoding: JsonEncoding,
}

impl Default for RespondWithJsonError {
    fn default() -> Self {
        Self {
            code: 400.into(),
            message: "An error occurred".into(),
            status: StatusCode::BAD_REQUEST,
            headers: HeaderMap::new(),
            encoding: JsonEncoding::default(),
        }
    }
}

impl Unit for RespondWithJsonError {
    type Kind = Job;
    type Output = Response;

    async fn handle(self) -> Response {
        #[derive(Serialize)]
        struct Envelope {
            status: u16,
            error: Details,
        }

        #[derive(Serialize)]
        struct Details {
            code: Value,
            message: String,
        }

        let body = Envelope {
            status: self.status.as_u16(),
            error: Details {
                code: self.code,
                message: self.message,
            },
        };
        encode(self.status, self.headers, self.encoding, &body)
    }
}

/// Respond with a Laravel template, optional status, and headers.
pub struct RespondWithView<T> {
    pub template: String,
    pub data: T,
    pub status: StatusCode,
    pub headers: HeaderMap,
}

impl<T> RespondWithView<T> {
    pub fn new(template: impl Into<String>, data: T) -> Self {
        Self {
            template: template.into(),
            data,
            status: StatusCode::OK,
            headers: HeaderMap::new(),
        }
    }
}

impl<T: IntoViewData + Send> Unit for RespondWithView<T> {
    type Kind = Job;
    type Output = View;

    async fn handle(self) -> View {
        let mut view = view(self.template, self.data).with_status(self.status);
        for (name, value) in &self.headers {
            view = view.with_header(name.clone(), value.clone());
        }
        view
    }
}

fn encode(status: StatusCode, mut headers: HeaderMap, encoding: JsonEncoding, body: &impl Serialize) -> Response {
    let body = match encoding {
        JsonEncoding::Compact => serde_json::to_vec(body).map_err(encoding_error),
        JsonEncoding::Pretty => serde_json::to_vec_pretty(body).map_err(encoding_error),
        JsonEncoding::Php(options) => php_json::encode(body, options)
            .and_then(|body| match body.last_error {
                Some(code @ (ErrorCode::Depth | ErrorCode::Utf8)) => Err(EncodeError { code, throws: false }),
                _ => Ok(body.json.into_bytes()),
            })
            .map_err(encoding_error),
    };

    match body {
        Ok(body) => {
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
            (status, headers, body).into_response()
        }
        Err(error) => error.into_response(),
    }
}

fn encoding_error(error: impl std::error::Error + Send + Sync + 'static) -> laravel::Error {
    laravel::Error::new(StatusCode::INTERNAL_SERVER_ERROR, error)
}
