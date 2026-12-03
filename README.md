# Laravel Lucid Rust

Laravel Lucid Rust brings [Lucid Architecture](https://github.com/lucidarch/lucid) to Laravel for Rust. Use a **Feature** for a use case, an **Operation** for a reusable sequence of steps, and a **Job** for one step. HTTP handlers validate input and return responses. The application logic stays in units you can call from handlers, commands, workers, or tests.

Requires Rust 1.99 or later. The examples use Laravel for Rust 0.1.4 and the Laravel application layout.

- [Install the package](#install-the-package)
- [Build a quote endpoint](#build-a-quote-endpoint)
- [Test a feature with a mock](#test-a-feature-with-a-mock)
- [Send work to a queue](#send-work-to-a-queue)
- [Read named arguments and resolve services](#read-named-arguments-and-resolve-services)
- [Use response jobs and lifecycle events](#use-response-jobs-and-lifecycle-events)
- [Use the CLI](#use-the-cli)
- [Troubleshooting](#troubleshooting)

## Install the package

From the root of an existing Laravel for Rust application, add this entry under `[dependencies]` in `Cargo.toml` once the package is available on crates.io.

```toml
lucid-rust = { package = "laravel-lucid-rust", version = "0.1.0", default-features = false, features = ["laravel"] }
```

For a local checkout, use a path relative to your application's `Cargo.toml`. The following path matches an application that keeps the package in `crates/lucid-rust`.

```toml
lucid-rust = { package = "laravel-lucid-rust", path = "crates/lucid-rust", default-features = false, features = ["laravel"] }
```

The `laravel` feature adds the HTTP, validation, queue, and event integrations. Install the `lucid` CLI separately if you want generators. Rust code imports the package as `lucid_rust`.

## Build a quote endpoint

A customer submits a quantity. The handler validates it, a Feature starts the quote, an Operation calculates the total, and a Job supplies the unit price. This example uses one fixed product and a fixed delivery fee. Prices are integers in cents.

| Role | Example | How to call it |
| --- | --- | --- |
| HTTP handler | Read the quantity and return JSON | Register it on a Laravel route |
| `Feature` | Quote an order | `serve(feature).await` |
| `Operation` | Add the item subtotal and delivery fee | `run(operation).await` |
| `Job` | Get the unit price | `run(job).await` |

### Write the handler and units

Create `src/http/handlers/quotes.rs`. Keeping the example in one file makes it easy to paste into a starter application. As the code grows, move shared jobs and operations into a domain module and keep the handler focused on HTTP.

```rust,ignore
use laravel::http::Response;
use laravel::prelude::Valid;
use lucid_rust::http::RespondWithJson;
use lucid_rust::{Feature, Job, Operation, Unit, run, serve};
use serde::Serialize;

#[laravel::input]
#[validate(anyone)]
pub struct QuoteRequest {
    #[validate(required, min_value(1), max_value(100))]
    pub quantity: u32,
}

pub async fn store(Valid(input): Valid<QuoteRequest>) -> Response {
    let quote = serve(QuoteOrder { quantity: input.quantity }).await;
    run(RespondWithJson::new(quote)).await
}

struct QuoteOrder {
    quantity: u32,
}

impl Unit for QuoteOrder {
    type Kind = Feature;
    type Output = QuoteTotals;

    async fn handle(self) -> Self::Output {
        run(CalculateTotal { quantity: self.quantity }).await
    }
}

struct CalculateTotal {
    quantity: u32,
}

#[derive(Serialize)]
struct QuoteTotals {
    currency: &'static str,
    unit_price_cents: u64,
    delivery_cents: u64,
    total_cents: u64,
}

impl Unit for CalculateTotal {
    type Kind = Operation;
    type Output = QuoteTotals;

    async fn handle(self) -> Self::Output {
        let unit_price_cents = run(GetUnitPrice).await;
        let delivery_cents = 500;

        QuoteTotals {
            currency: "USD",
            unit_price_cents,
            delivery_cents,
            total_cents: u64::from(self.quantity) * unit_price_cents + delivery_cents,
        }
    }
}

pub struct GetUnitPrice;

impl Unit for GetUnitPrice {
    type Kind = Job;
    type Output = u64;

    async fn handle(self) -> Self::Output {
        1200
    }
}
```

Every unit implements `Unit`, names its role in `Kind`, and declares the result type in `Output`. For a step that can fail, use a `Result` as its output and propagate the error with `?` in the caller. For a unit holding a borrowed value, use `serve_borrowed` or `run_borrowed`. Owned units use `serve` and `run` and participate in scoped mocks.

### Register the endpoint

Add `pub mod quotes;` to `src/http/handlers/mod.rs`. Import `quotes` from `crate::http::handlers` in `src/routes/api.rs`, then add this line inside the existing `routes` function.

```rust,ignore
route.post("/quotes", quotes::store);
```

Start the Laravel application with `cargo run`. In a second terminal, send a request. Laravel's standard API route group adds the `/api` prefix.

```sh
curl -sS http://127.0.0.1:8000/api/quotes \
  -H 'Accept: application/json' \
  -H 'Content-Type: application/json' \
  -d '{"quantity":3}'
```

The endpoint returns HTTP 200. Three items at $12.00 plus $5.00 delivery cost $41.00.

```json
{
  "data": {
    "currency": "USD",
    "unit_price_cents": 1200,
    "delivery_cents": 500,
    "total_cents": 4100
  },
  "status": 200
}
```

A request with `{"quantity":0}` returns HTTP 422 when the client asks for JSON. Laravel validates the input before invoking the handler.

## Test a feature with a mock

Replace the fixed price with $10.00 for one request. The HTTP handler, Feature, and Operation still run normally. In a standard Laravel for Rust application with `[lib] name = "app"`, save this example as `tests/quotes.rs`.

```rust,ignore
use app::http::handlers::quotes::GetUnitPrice;
use laravel::testing::prelude::*;
use lucid_rust::testing::UnitMocks;

#[laravel::test]
async fn quotes_an_order_using_a_mocked_price(app: Application) {
    let mut mocks = UnitMocks::default();
    mocks.expect::<GetUnitPrice>(1, |_| true, |_| 1000);

    mocks.scope(async {
        app.post("/api/quotes")
            .json(json!({ "quantity": 3 }))
            .await
            .assert_ok()
            .assert_json(json!({ "data": { "total_cents": 3500 } }));
    }).await;

    mocks.assert_satisfied();
}
```

Run `cargo test --test quotes`. In `expect`, the first argument is the expected call count, the second checks the unit's inputs, and the third supplies the return value. Use `forbid::<YourJob>()` when a job must not run. Use `expect_method` for a partial mock of a method that calls `testing::method` or `testing::method_async`. Those hooks keep the rest of the unit's logic active.

## Send work to a queue

Use a queued unit for work that can finish after the HTTP response. This example prints an order ID so you can see the worker pick up the job. Save it as `src/jobs/log_order.rs` and declare the module under `src/jobs`.

```rust,ignore
use laravel::queue::{Queueable, job};
use lucid_rust::queue::{run_in_queue, run_on_queue};
use lucid_rust::{Job, Unit};

#[derive(Queueable)]
pub struct LogOrder {
    pub order_id: u64,
}

impl Unit for LogOrder {
    type Kind = Job;
    type Output = laravel::Result<()>;

    async fn handle(self) -> Self::Output {
        println!("Processed order {}", self.order_id);
        Ok(())
    }

    async fn dispatch(self) -> Self::Output {
        run_in_queue(self).await.map(|_| ())
    }
}

#[job]
impl LogOrder {
    async fn handle(self) -> laravel::Result<()> {
        Unit::handle(self).await
    }
}

pub async fn queue_order(order_id: u64) -> laravel::Result<()> {
    run_on_queue(LogOrder { order_id }, "billing").await?;
    Ok(())
}
```

Call `queue_order(42).await?` from a handler or command to submit the job to `billing`. Calling `run(LogOrder { order_id: 42 }).await?` uses the default queue because this unit's `dispatch` method submits it to Laravel. The worker calls `Unit::handle` to execute the work. Use owned values such as IDs in a queue payload.

For a local database queue, configure `QUEUE_CONNECTION=database` in your application's `.env`, apply the Laravel queue table migrations, and run the worker in another terminal.

```sh
cargo run -- migrate
cargo run -- queue:work --queue=billing
```

For immediate execution during development, set `QUEUE_CONNECTION=sync`. In a test, use `laravel::queue::fake()` to assert which jobs were submitted without running their work.

## Read named arguments and resolve services

### Take validated input from the request

The quote endpoint uses Laravel's `Valid<T>` extractor. Use `marshal_validated_request` when you need to merge query parameters, body fields, and values chosen by the server before applying Laravel's validation. This also works with validated multipart uploads.

```rust,ignore
use laravel::http::{Json, Request};
use lucid_rust::arguments::{Arguments, marshal_validated_request};
use serde_json::{Value, json};

#[laravel::input]
#[validate(anyone)]
struct ShippingInput {
    #[validate(required)]
    warehouse: String,
    #[validate(required, min_value(1))]
    quantity: u32,
}

pub async fn preview(request: Request) -> laravel::Result<Json<Value>> {
    let overrides = Arguments::from_iter([("warehouse".into(), "central".into())]);
    let input: ShippingInput = marshal_validated_request(request, overrides).await?;

    Ok(Json(json!({
        "warehouse": input.warehouse,
        "quantity": input.quantity
    })))
}
```

Explicit overrides win over the body, and the body wins over the query string. For example, if the query says `warehouse=west` and the body says `{"warehouse":"east","quantity":3}`, the handler uses `central` and quantity `3`. On a field that can hold null, an explicit null overrides a lower-priority value. A Serde default applies when the field is absent.

Use `serve_request` and `run_request` when the unit itself is the typed input and you only need to decode and dispatch it. Keep `Valid<T>` or `marshal_validated_request` in handlers that must enforce validation or authorization rules.

### Construct a unit with a container dependency

Implement `FromArguments` when a caller supplies named values and a unit also needs a registered Laravel service. The example below gets `quantity` from the caller and the price from the container.

```rust,ignore
use laravel::container::{Inject, resolve};
use lucid_rust::arguments::{Arguments, FromArguments, marshal, run_with};
use lucid_rust::{Job, Unit};

pub struct CatalogPrice(pub u64);

struct ReadSubtotal {
    quantity: u32,
    price: Inject<CatalogPrice>,
}

impl Unit for ReadSubtotal {
    type Kind = Job;
    type Output = u64;

    async fn handle(self) -> Self::Output {
        u64::from(self.quantity) * self.price.0
    }
}

impl FromArguments for ReadSubtotal {
    async fn from_arguments(arguments: Arguments) -> laravel::Result<Self> {
        #[derive(serde::Deserialize)]
        struct Input {
            quantity: u32,
        }

        let input: Input = marshal(arguments)?;
        let price = resolve::<CatalogPrice>().await?;
        Ok(Self { quantity: input.quantity, price })
    }
}

pub async fn subtotal(quantity: u32) -> laravel::Result<u64> {
    let arguments = Arguments::from_iter([("quantity".into(), quantity.into())]);
    run_with::<ReadSubtotal>(arguments).await
}
```

Register the service in your application's `with_services` callback using `app.instance(CatalogPrice(1200));`. Call `subtotal(3).await?` in a Laravel handler or command to get `3600`. Use `serve_with` for a Feature with the same kind of constructor. Use `serve_request_with` or `run_request_with` when the named arguments originate in an HTTP request.

## Use response jobs and lifecycle events

| Job | Use it for |
| --- | --- |
| `RespondWithJson::new(data)` | A JSON response with `data` and a numeric `status` |
| `RespondWithJsonError` | A JSON response with `error.code`, `error.message`, and `status` |
| `RespondWithView::new("orders.receipt", data)` | A Laravel view, such as `resources/views/orders/receipt.html` |

Call `run(response_job).await` to build the response. Set the job's `status` and `headers` before calling `run` if the defaults do not fit. To keep the wire format of a PHP endpoint that used `JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES`, configure the JSON job like this.

```rust,ignore
use lucid_rust::http::{JsonEncoding, RespondWithJson};
use lucid_rust::php_json::Options;

let mut response = RespondWithJson::new("Підтверджено / Confirmed");
response.encoding = JsonEncoding::Php(
    Options::UNESCAPED_UNICODE | Options::UNESCAPED_SLASHES,
);
```

The default JSON encoding uses PHP's option mask `0`. Use `Options::from_bits(mask)` to reuse an existing numeric mask. `JsonEncoding::Compact` and `JsonEncoding::Pretty` use Serde's native JSON encoding.

Within a Laravel application scope, `FeatureStarted` fires before a Feature executes. `JobStarted` and `OperationStarted` fire after the respective dispatch returns. For queued work, this indicates submission rather than completion by a worker. Listen through Laravel's event system. Each event includes the Rust type name and any fields the unit exposes through `Unit::event_arguments`.

## Use the CLI

Install from a local checkout using the path to the crate's `Cargo.toml`.

```sh
cargo install --path crates/lucid-rust --locked --no-default-features --features cli
lucid --help
```

After the release is available on crates.io, replace `--path crates/lucid-rust` with the package name.

```sh
cargo install laravel-lucid-rust --locked --no-default-features --features cli
```

Run generators from the application's root. Choose `init:micro` to place Features and Operations in `src/features` and `src/operations`. Choose `init:monolith` to group Features and Operations by service under `src/services/<service>`. Both layouts can share Jobs and Requests under `src/domains/<domain>`.

### Scaffold a service

In an existing Laravel application, the following commands create an `orders` service, a Feature, a queueable Job, and a service migration. The generated files are starting points for your application logic.

```sh
lucid init:monolith orders
lucid make:feature CreateOrder orders
lucid make:job LogOrder orders --queue
lucid make:migration create_orders_table orders
lucid list:features orders
lucid describe:feature CreateOrder --service orders
```

In `src/app.rs`, register the generated provider in the `Application::configure()` chain.

```rust,ignore
.with_providers(|providers| {
    providers.add(crate::services::orders::OrdersServiceProvider);
})
```

The provider mounts the service's web and API routes, views, and migrations. With the standard API prefix, the generated API entry point is `GET /api/orders`. Add `crate::services::orders::routes::channels(channel);` to the application's existing broadcast callback if you define service channels. Once you have filled in the migration, run `cargo run -- migrate`.

To create a new application with the Laravel for Rust installer, run `lucid new shop --monolith`. During local development you can pass `--lucid-path /absolute/path/to/lucid-rust` to use a checkout instead of a registry release. Use `--root PATH` to point a generator at a different application.

### Command reference

| Task | Command |
| --- | --- |
| Create an app | `lucid new [NAME] [--monolith] [--lucid-path PATH]`. Omit `NAME` to use the current empty directory. |
| Set up a layout | `lucid init:micro` or `lucid init:monolith [SERVICE]` |
| Rename the Cargo package | `lucid src:name NAME`. The starter's `app` library name supports Laravel's discovery. |
| Manage services | `lucid make:service NAME`, `lucid list:services`, `lucid delete:service NAME` |
| Manage features | `lucid make:feature NAME [SERVICE]` and `lucid delete:feature NAME [SERVICE]`. Use slashes for nested names. |
| Inspect features | `lucid list:features [SERVICE]` or `lucid describe:feature NAME [--service SERVICE]`. The description lists dispatches visible in the source. |
| Manage jobs | `lucid make:job NAME DOMAIN [--queue]` and `lucid delete:job NAME DOMAIN` |
| Manage operations | `lucid make:operation NAME [SERVICE] [--queue] [--job PATH]` and `lucid delete:operation NAME [SERVICE]`. Repeat `--job` to add more constructors. |
| Generate handlers | `lucid make:controller NAME [SERVICE] [--resource]`. `--resource` creates all seven CRUD handlers. |
| Manage models | `lucid make:model NAME` and `lucid delete:model NAME` |
| Manage policies | `lucid make:policy NAME` and `lucid delete:policy NAME` |
| Manage request types | `lucid make:request NAME DOMAIN` and `lucid delete:request NAME DOMAIN` |
| Generate a migration | `lucid make:migration NAME [SERVICE]`. Use `--create TABLE` or `--table TABLE` to select a template explicitly. |

Service translations live in `resources/lang/<locale>/messages.json` inside the service. Read a key with `TRANSLATIONS.get("en", "messages.welcome")?`. This returns `Option<String>` and can fall back to the service's default locale.

## Troubleshooting

| What you see | What to check |
| --- | --- |
| `404` from the quote endpoint | Confirm `pub mod quotes;`, the route registration in `src/routes/api.rs`, and the `/api/quotes` URL. |
| `422` from the quote endpoint | Send a JSON integer from 1 to 100 as `quantity`. A JSON response supplies the validation error. |
| A queued job remains pending | Check `QUEUE_CONNECTION` and confirm the worker listens on the queue you chose, such as `billing`. |
| Generated service routes or migrations are missing | Register its provider in `with_providers`, then run the app or migration command again. |
| `lucid new` launches the PHP installer | Pass the Laravel for Rust CLI location with `--installer PATH`. |
| A mock reports unexpected arguments or excess calls | Check the predicate, call count, and the scope around the request. |

## Contributing

From the crate directory, run `cargo test --locked`. To compare PHP JSON flags, error codes, and output against a local PHP binary, run:

```sh
LUCID_PHP="$(command -v php)" cargo test --locked
```

## License

MIT. See [LICENSE](LICENSE). The architecture and unit names come from [Lucid Architecture](https://github.com/lucidarch/lucid).
