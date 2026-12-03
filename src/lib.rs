#![doc = include_str!("../README.md")]

use std::future::Future;

#[cfg(feature = "laravel")]
pub mod arguments;
#[cfg(feature = "laravel")]
pub mod events;
#[cfg(feature = "laravel")]
pub mod http;
#[cfg(feature = "laravel")]
pub mod localization;
#[cfg(feature = "laravel")]
pub mod php_json;
#[cfg(feature = "laravel")]
pub mod queue;
pub mod testing;
#[cfg(feature = "laravel")]
pub mod validation;

/// An application use case served by an HTTP handler, command, or other entry point.
pub enum Feature {}

/// A reusable flow that composes jobs or other operations.
pub enum Operation {}

/// A focused step that runs inline and returns an output.
pub enum Job {}

/// A role that a Lucid unit can implement. Use [`Feature`], [`Operation`], or [`Job`].
pub trait Kind: sealed::Sealed + 'static {}

/// A role that can be passed to [`run`]. Implemented for [`Job`] and [`Operation`].
pub trait Runnable: Kind {}

impl Kind for Feature {}
impl Kind for Operation {}
impl Kind for Job {}
impl Runnable for Operation {}
impl Runnable for Job {}

/// A typed piece of application work. Store its inputs and dependencies on the unit.
pub trait Unit: Send {
    type Kind: Kind;
    type Output: Send;

    /// Execute this unit. Use a `Result` output for fallible work.
    fn handle(self) -> impl Future<Output = Self::Output> + Send;

    /// Dispatch the unit. Queueable units can override this to enqueue themselves.
    fn dispatch(self) -> impl Future<Output = Self::Output> + Send
    where
        Self: Sized,
    {
        self.handle()
    }

    /// Arguments explicitly exposed to Laravel lifecycle listeners.
    #[cfg(feature = "laravel")]
    fn event_arguments(&self) -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }
}

/// Execute a feature within the caller's async task.
pub async fn serve<F: Unit<Kind = Feature> + 'static>(feature: F) -> F::Output {
    execute(feature, |unit| testing::handle(unit, Unit::handle)).await
}

/// Serve a feature borrowing caller-owned data.
pub async fn serve_borrowed<F: Unit<Kind = Feature>>(feature: F) -> F::Output {
    execute(feature, Unit::handle).await
}

/// Dispatch a job or operation using its inline or queued behavior.
///
/// ```compile_fail
/// use lucid_rust::{Feature, Unit, run};
///
/// struct ShowOrder;
///
/// impl Unit for ShowOrder {
///     type Kind = Feature;
///     type Output = ();
///
///     async fn handle(self) {}
/// }
///
/// let _future = run(ShowOrder);
/// ```
pub async fn run<U: Unit + 'static>(unit: U) -> U::Output
where
    U::Kind: Runnable,
{
    execute(unit, |unit| testing::handle(unit, Unit::dispatch)).await
}

/// Dispatch a job or operation borrowing caller-owned data.
pub async fn run_borrowed<U: Unit>(unit: U) -> U::Output
where
    U::Kind: Runnable,
{
    execute(unit, Unit::dispatch).await
}

async fn execute<U, F>(unit: U, handle: impl FnOnce(U) -> F) -> U::Output
where
    U: Unit,
    F: Future<Output = U::Output> + Send,
{
    #[cfg(feature = "laravel")]
    let event = events::Lifecycle::for_unit(&unit).before().await;
    let output = handle(unit).await;
    #[cfg(feature = "laravel")]
    event.after().await;
    output
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for super::Feature {}
    impl Sealed for super::Operation {}
    impl Sealed for super::Job {}
}
