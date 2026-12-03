//! Lifecycle events delivered through Laravel's event dispatcher.

use std::any::{TypeId, type_name};

use laravel::{context::Context, event};
use serde_json::{Map, Value};

use crate::{Feature, Job, Unit};

macro_rules! started_event {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name {
            pub name: &'static str,
            pub arguments: Map<String, Value>,
        }
    };
}

started_event!(FeatureStarted, "Dispatched before serving a feature.");
started_event!(JobStarted, "Dispatched when an inline job returns.");
started_event!(OperationStarted, "Dispatched when an inline operation returns.");

pub(crate) enum Lifecycle {
    OutsideApplication,
    Feature(FeatureStarted),
    Job(JobStarted),
    Operation(OperationStarted),
}

impl Lifecycle {
    pub(crate) fn for_unit<U: Unit>(unit: &U) -> Self {
        if Context::current().is_none() {
            return Self::OutsideApplication;
        }

        let name = type_name::<U>();
        let arguments = unit.event_arguments();
        let kind = TypeId::of::<U::Kind>();

        if kind == TypeId::of::<Feature>() {
            Self::Feature(FeatureStarted { name, arguments })
        } else if kind == TypeId::of::<Job>() {
            Self::Job(JobStarted { name, arguments })
        } else {
            Self::Operation(OperationStarted { name, arguments })
        }
    }

    pub(crate) async fn before(self) -> Self {
        match self {
            Self::Feature(event) => {
                report(event::dispatch(event).await);
                Self::OutsideApplication
            }
            event => event,
        }
    }

    pub(crate) async fn after(self) {
        match self {
            Self::Job(event) => report(event::dispatch(event).await),
            Self::Operation(event) => report(event::dispatch(event).await),
            _ => {}
        }
    }
}

fn report(result: laravel::Result<()>) {
    if let Err(error) = result {
        laravel::report(error);
    }
}
