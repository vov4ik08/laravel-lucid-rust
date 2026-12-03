//! Task-local, typed unit expectations for feature and operation tests.

use std::any::{Any, TypeId, type_name};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{Feature, Runnable, Unit, run, serve};

tokio::task_local! {
    static ACTIVE: UnitMocks;
}

type ErasedExpectation = Arc<dyn Any + Send + Sync>;

/// A set of independent mock expectations for a test.
#[derive(Clone, Default)]
pub struct UnitMocks {
    by_type: HashMap<TypeId, Vec<ErasedExpectation>>,
    methods: HashMap<(TypeId, &'static str), Vec<ErasedExpectation>>,
    expectations: Vec<Arc<Calls>>,
}

struct Calls {
    name: &'static str,
    expected: usize,
    actual: AtomicUsize,
}

struct Expectation<U: Unit> {
    matches: Box<dyn Fn(&U) -> bool + Send + Sync>,
    answer: Box<dyn Fn(U) -> U::Output + Send + Sync>,
    calls: Arc<Calls>,
}

type MethodMatch<U, A> = dyn Fn(&U, &A) -> bool + Send + Sync;
type MethodAnswer<U, A, R> = dyn Fn(&U, A) -> R + Send + Sync;

struct MethodExpectation<U, A, R> {
    matches: Box<MethodMatch<U, A>>,
    answer: Box<MethodAnswer<U, A, R>>,
    calls: Arc<Calls>,
}

impl Calls {
    fn take(&self) -> bool {
        self.actual
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |actual| {
                (actual < self.expected).then(|| actual + 1)
            })
            .is_ok()
    }
}

impl UnitMocks {
    /// Expect exactly `times` calls matching a constructor argument predicate.
    pub fn expect<U>(
        &mut self,
        times: usize,
        matches: impl Fn(&U) -> bool + Send + Sync + 'static,
        answer: impl Fn(U) -> U::Output + Send + Sync + 'static,
    ) -> &mut Self
    where
        U: Unit + 'static,
    {
        let calls = Arc::new(Calls {
            name: type_name::<U>(),
            expected: times,
            actual: 0.into(),
        });
        self.by_type
            .entry(TypeId::of::<U>())
            .or_default()
            .push(Arc::new(Expectation::<U> {
                matches: Box::new(matches),
                answer: Box::new(answer),
                calls: Arc::clone(&calls),
            }));
        self.expectations.push(calls);
        self
    }

    /// Verify dispatch without running the unit. Return the output's default value.
    pub fn expect_dispatch<U>(
        &mut self,
        times: usize,
        matches: impl Fn(&U) -> bool + Send + Sync + 'static,
    ) -> &mut Self
    where
        U: Unit + 'static,
        U::Output: Default,
    {
        self.expect::<U>(times, matches, |_| U::Output::default())
    }

    /// Fail if a unit of this type is dispatched.
    pub fn forbid<U: Unit + 'static>(&mut self) -> &mut Self {
        self.expect::<U>(0, |_| true, |_| unreachable!("forbidden dispatch"))
    }

    /// Substitute one method while leaving the unit and its other methods active.
    pub fn expect_method<U, A, R>(
        &mut self,
        name: &'static str,
        times: usize,
        matches: impl Fn(&U, &A) -> bool + Send + Sync + 'static,
        answer: impl Fn(&U, A) -> R + Send + Sync + 'static,
    ) -> &mut Self
    where
        U: Unit + 'static,
        A: 'static,
        R: 'static,
    {
        let calls = Arc::new(Calls {
            name,
            expected: times,
            actual: 0.into(),
        });
        self.methods
            .entry((TypeId::of::<U>(), name))
            .or_default()
            .push(Arc::new(MethodExpectation {
                matches: Box::new(matches),
                answer: Box::new(answer),
                calls: Arc::clone(&calls),
            }));
        self.expectations.push(calls);
        self
    }

    /// Make these expectations active while polling a future.
    pub async fn scope<F: Future>(&self, future: F) -> F::Output {
        ACTIVE.scope(self.clone(), future).await
    }

    /// Assert the expected call counts, including calls that never happened.
    pub fn assert_satisfied(&self) {
        for calls in &self.expectations {
            assert_eq!(
                calls.actual.load(Ordering::Relaxed),
                calls.expected,
                "unexpected call count for {}",
                calls.name,
            );
        }
    }

    fn find<U: Unit + 'static>(&self, unit: &U) -> Option<Arc<Expectation<U>>> {
        let entries = self.by_type.get(&TypeId::of::<U>())?;
        for entry in entries {
            let expectation = Arc::clone(entry)
                .downcast::<Expectation<U>>()
                .unwrap_or_else(|_| unreachable!());
            if (expectation.matches)(unit) && expectation.calls.take() {
                return Some(expectation);
            }
        }
        panic!("unexpected arguments or excess calls for {}", type_name::<U>());
    }

    fn method<U: Unit + 'static, A: 'static, R: 'static>(
        &self,
        name: &'static str,
        unit: &U,
        arguments: &A,
    ) -> Option<Arc<MethodExpectation<U, A, R>>> {
        let entries = self.methods.get(&(TypeId::of::<U>(), name))?;
        for entry in entries {
            let expectation = Arc::clone(entry)
                .downcast::<MethodExpectation<U, A, R>>()
                .unwrap_or_else(|_| panic!("incorrect signature for mocked method {}::{name}", type_name::<U>()));
            if (expectation.matches)(unit, arguments) && expectation.calls.take() {
                return Some(expectation);
            }
        }
        panic!("unexpected arguments or excess calls for {}::{name}", type_name::<U>());
    }
}

/// Serve a feature with the active mock expectations. See also [serve].
pub async fn serve_mockable<U: Unit<Kind = Feature> + 'static>(unit: U) -> U::Output {
    serve(unit).await
}

/// Run a unit with the active mock expectations. See also [run].
pub async fn run_mockable<U: Unit + 'static>(unit: U) -> U::Output
where
    U::Kind: Runnable,
{
    run(unit).await
}

/// Invoke a sync method that tests can override.
pub fn method<U, A, R>(unit: &U, name: &'static str, arguments: A, body: impl FnOnce(A) -> R) -> R
where
    U: Unit + 'static,
    A: 'static,
    R: 'static,
{
    match find_method(unit, name, &arguments) {
        Some(expectation) => (expectation.answer)(unit, arguments),
        None => body(arguments),
    }
}

/// Invoke an async method that tests can override.
pub async fn method_async<U, A, R, F>(unit: &U, name: &'static str, arguments: A, body: impl FnOnce(A) -> F) -> R
where
    U: Unit + 'static,
    A: 'static,
    R: 'static,
    F: Future<Output = R>,
{
    match find_method(unit, name, &arguments) {
        Some(expectation) => (expectation.answer)(unit, arguments),
        None => body(arguments).await,
    }
}

fn find_method<U: Unit + 'static, A: 'static, R: 'static>(
    unit: &U,
    name: &'static str,
    arguments: &A,
) -> Option<Arc<MethodExpectation<U, A, R>>> {
    ACTIVE
        .try_with(|mocks| mocks.method(name, unit, arguments))
        .ok()
        .flatten()
}

pub(crate) async fn handle<U, F>(unit: U, dispatch: impl FnOnce(U) -> F) -> U::Output
where
    U: Unit + 'static,
    F: Future<Output = U::Output> + Send,
{
    let expectation = ACTIVE.try_with(|mocks| mocks.find(&unit)).ok().flatten();
    if let Some(expectation) = expectation {
        return (expectation.answer)(unit);
    }

    dispatch(unit).await
}
