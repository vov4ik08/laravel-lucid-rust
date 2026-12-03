//! Resolve named constructor arguments from a request, overrides, and the container.

use std::future::Future;

use laravel::http::{QueryInput, Request, StatusCode};
use laravel::validation::{FromInput, Validate, ValidatesRequest};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{Feature, Runnable, Unit, run, serve};

/// Named, serializable arguments. Explicit overrides take precedence, including explicit nulls.
pub type Arguments = Map<String, Value>;

/// Merge a set of explicit overrides into named source arguments.
pub fn merge(mut source: Arguments, overrides: Arguments) -> Arguments {
    source.extend(overrides);
    source
}

/// Deserialize a unit from named arguments. Serde defaults apply to absent fields.
pub fn marshal<U: DeserializeOwned>(arguments: Arguments) -> laravel::Result<U> {
    serde_json::from_value(Value::Object(arguments)).map_err(invalid)
}

/// Decode request input using Laravel's form/JSON conversion, following Lucid's argument precedence.
///
/// Query values fill in absent body values. Explicit overrides take precedence over both.
pub async fn marshal_request<U: FromInput>(request: Request, overrides: Arguments) -> laravel::Result<U> {
    merged_request(request, overrides).await?.parse()
}

/// Marshal request arguments through Laravel's authorization and validation rules.
pub async fn marshal_validated_request<U: DeserializeOwned + ValidatesRequest + Send>(
    request: Request,
    overrides: Arguments,
) -> laravel::Result<U> {
    Ok(merged_request(request, overrides).await?.validate().await?)
}

async fn merged_request(mut request: Request, overrides: Arguments) -> laravel::Result<Request> {
    request.load_input().await?;
    let query = request.query::<QueryArguments>().await?.fields;
    request.transform_input(move |body| {
        *body = merge(merge(query.clone(), std::mem::take(body)), overrides.clone());
    });
    Ok(request)
}

/// Resolve dependencies or supply other typed arguments when constructing a unit.
pub trait FromArguments: Unit + Sized {
    fn from_arguments(arguments: Arguments) -> impl Future<Output = laravel::Result<Self>> + Send;
}

/// Construct and serve a feature from named arguments.
pub async fn serve_with<U: FromArguments<Kind = Feature> + 'static>(
    arguments: Arguments,
) -> laravel::Result<U::Output> {
    Ok(serve(U::from_arguments(arguments).await?).await)
}

/// Construct and run a job or operation from named arguments.
pub async fn run_with<U: FromArguments + 'static>(arguments: Arguments) -> laravel::Result<U::Output>
where
    U::Kind: Runnable,
{
    Ok(run(U::from_arguments(arguments).await?).await)
}

/// Serve a feature constructed directly from request input.
pub async fn serve_request<U: Unit<Kind = Feature> + FromInput + 'static>(
    request: Request,
    overrides: Arguments,
) -> laravel::Result<U::Output> {
    Ok(serve(marshal_request::<U>(request, overrides).await?).await)
}

/// Dispatch a job or operation constructed directly from request input.
pub async fn run_request<U: Unit + FromInput + 'static>(
    request: Request,
    overrides: Arguments,
) -> laravel::Result<U::Output>
where
    U::Kind: Runnable,
{
    Ok(run(marshal_request::<U>(request, overrides).await?).await)
}

/// Resolve and serve a feature using named request arguments and its unit factory.
pub async fn serve_request_with<U: FromArguments<Kind = Feature> + 'static>(
    request: Request,
    overrides: Arguments,
) -> laravel::Result<U::Output> {
    serve_with::<U>(marshal_request(request, overrides).await?).await
}

/// Resolve and dispatch a unit using named request arguments and its unit factory.
pub async fn run_request_with<U: FromArguments + 'static>(
    request: Request,
    overrides: Arguments,
) -> laravel::Result<U::Output>
where
    U::Kind: Runnable,
{
    run_with::<U>(marshal_request(request, overrides).await?).await
}

fn invalid(error: serde_json::Error) -> laravel::Error {
    laravel::Error::new(StatusCode::UNPROCESSABLE_ENTITY, error)
}

#[derive(Validate)]
struct QueryArguments {
    fields: Arguments,
}

impl<'de> Deserialize<'de> for QueryArguments {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self {
            fields: Arguments::deserialize(deserializer)?,
        })
    }
}

impl QueryInput for QueryArguments {}
