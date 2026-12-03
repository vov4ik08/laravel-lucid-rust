//! Dispatch serializable Lucid jobs and operations using Laravel's queue.

use laravel::queue::{self, Job as LaravelJob, PendingDispatch};

use crate::{Job, Operation, Runnable, Unit};

/// A Lucid job with a registered Laravel queue handler.
pub trait QueueableJob: Unit<Kind = Job> + LaravelJob {}

impl<T: Unit<Kind = Job> + LaravelJob> QueueableJob for T {}

/// A Lucid operation with a registered Laravel queue handler.
pub trait QueueableOperation: Unit<Kind = Operation> + LaravelJob {}

impl<T: Unit<Kind = Operation> + LaravelJob> QueueableOperation for T {}

/// Queue a Lucid job or operation. Await to submit it to the configured connection.
pub fn run_in_queue<U>(unit: U) -> PendingDispatch<U>
where
    U: Unit + LaravelJob,
    U::Kind: Runnable,
{
    queue::dispatch(unit)
}

/// Queue a unit on a named queue.
pub fn run_on_queue<U>(unit: U, queue: impl Into<String>) -> PendingDispatch<U>
where
    U: Unit + LaravelJob,
    U::Kind: Runnable,
{
    run_in_queue(unit).on_queue(queue)
}

/// Resolve named constructor arguments and prepare a job or operation for dispatch.
pub async fn run_in_queue_with<U>(arguments: crate::arguments::Arguments) -> laravel::Result<PendingDispatch<U>>
where
    U: crate::arguments::FromArguments + LaravelJob,
    U::Kind: Runnable,
{
    Ok(run_in_queue(U::from_arguments(arguments).await?))
}

/// Marshal request input and prepare a job or operation for dispatch.
pub async fn run_in_queue_request<U>(
    request: laravel::http::Request,
    overrides: crate::arguments::Arguments,
) -> laravel::Result<PendingDispatch<U>>
where
    U: Unit + LaravelJob + laravel::validation::FromInput,
    U::Kind: Runnable,
{
    Ok(run_in_queue(
        crate::arguments::marshal_request(request, overrides).await?,
    ))
}
