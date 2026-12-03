//! Standalone validation for Lucid units, commands, and imported data.

pub use laravel::validation::{Validate, ValidationError};

/// The errors from validating a Laravel input outside an HTTP extractor.
pub type InvalidInput = ValidationError;

/// Check the input and return it on success.
pub async fn validate<T: Validate + Sync>(input: T) -> Result<T, InvalidInput> {
    input.validate().await?;
    Ok(input)
}

/// Validate dynamic input against explicitly supplied rules.
pub async fn validate_with(
    rules: &laravel::validation::Rules,
    input: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), InvalidInput> {
    rules.validate(input).await
}
