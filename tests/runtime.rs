#![cfg(feature = "laravel")]

use laravel::http::{HeaderValue, Json, Request, StatusCode, UploadedFile};
use laravel::queue::{Queueable, job};
use laravel::testing::prelude::*;
use lucid_rust::arguments::{Arguments, FromArguments, marshal, marshal_validated_request, run_with, serve_request};
use lucid_rust::events::{FeatureStarted, JobStarted, OperationStarted};
use lucid_rust::http::{JsonEncoding, RespondWithJson, RespondWithJsonError};
use lucid_rust::testing::{UnitMocks, method, method_async};
use lucid_rust::{Feature, Job, Operation, Unit, run, serve};

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_services(|app| {
            app.instance(PriceBook(12));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/orders", async || {
                    let data = serve(ShowOrder).await;
                    let mut response = RespondWithJson::new(data);
                    response.status = StatusCode::CREATED;
                    response.encoding = JsonEncoding::Pretty;
                    response.headers.insert("x-test", HeaderValue::from_static("lucid"));
                    run(response).await
                });
                route.get("/missing", async || run(RespondWithJsonError::default()).await);
                route.post("/quote", async |request: Request| {
                    let overrides = Arguments::from_iter([("warehouse".into(), "server".into())]);
                    let payload = serve_request::<QuoteRequest>(request, overrides).await?;
                    Ok::<_, laravel::Error>(Json(payload))
                });
                route.post("/attachment", async |request: Request| {
                    let overrides = Arguments::from_iter([("owner".into(), "server".into())]);
                    let input: InvoiceUpload = marshal_validated_request(request, overrides).await?;
                    Ok::<_, laravel::Error>(Json(json!({ "owner": input.owner, "bytes": input.file.size() })))
                });
                route.get("/php-json", async || {
                    let mut response = RespondWithJson::new(["<", "001"]);
                    response.encoding = JsonEncoding::Php(
                        lucid_rust::php_json::Options::HEX_TAG | lucid_rust::php_json::Options::NUMERIC_CHECK,
                    );
                    run(response).await
                });
            });
        })
        .create()
}

struct ShowOrder;
struct QuoteOrder;
struct FindPrice(u32);

impl Unit for ShowOrder {
    type Kind = Feature;
    type Output = u32;

    async fn handle(self) -> Self::Output {
        run(QuoteOrder).await
    }
}

impl Unit for QuoteOrder {
    type Kind = Operation;
    type Output = u32;

    async fn handle(self) -> Self::Output {
        run(FindPrice(17)).await
    }
}

impl Unit for FindPrice {
    type Kind = Job;
    type Output = u32;

    async fn handle(self) -> Self::Output {
        self.0 * 2
    }

    fn event_arguments(&self) -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::from_iter([("order_id".into(), self.0.into())])
    }
}

#[laravel::test(app = create)]
async fn serves_features_and_records_lifecycle_events(app: Application) {
    let fake = laravel::event::fake();
    let mut mocks = UnitMocks::default();
    mocks.expect::<FindPrice>(1, |job| job.0 == 17, |_| 50);
    mocks
        .scope(async {
            app.get("/orders")
                .await
                .assert_status(201)
                .assert_header("x-test", "lucid")
                .assert_json(json!({ "data": 50, "status": 201 }));
        })
        .await;
    mocks.assert_satisfied();

    fake.assert_dispatched_where::<FeatureStarted>(|event| event.name.ends_with("ShowOrder"));
    fake.assert_dispatched_where::<OperationStarted>(|event| event.name.ends_with("QuoteOrder"));
    fake.assert_dispatched_where::<JobStarted>(|event| event.arguments.get("order_id") == Some(&json!(17)));
    app.get("/missing").await.assert_status(400).assert_json(json!({
        "status": 400,
        "error": { "code": 400, "message": "An error occurred" },
    }));
}

#[derive(Queueable)]
struct SendInvoice {
    order_id: u32,
}

impl Unit for SendInvoice {
    type Kind = Job;
    type Output = laravel::Result<()>;

    async fn handle(self) -> Self::Output {
        Ok(())
    }

    async fn dispatch(self) -> Self::Output {
        lucid_rust::queue::run_in_queue(self).await.map(|_| ())
    }
}

#[job]
impl SendInvoice {
    async fn handle(self) -> laravel::Result<()> {
        Unit::handle(self).await
    }
}

#[laravel::test(app = create)]
async fn queues_units_on_named_laravel_queues(_app: Application) -> laravel::Result<()> {
    let fake = laravel::queue::fake();
    lucid_rust::queue::run_on_queue(SendInvoice { order_id: 42 }, "billing").await?;
    run(SendInvoice { order_id: 43 }).await?;
    fake.assert_pushed_times::<SendInvoice>(2);
    fake.assert_pushed_where::<SendInvoice>(|job| job.order_id == 42 && job.queue() == "billing");
    Ok(())
}

#[derive(serde::Deserialize, laravel::validation::Validate)]
struct ImportOrder {
    #[validate(required)]
    buyer: String,
}

#[laravel::test(app = create)]
async fn validates_inputs_outside_http(_app: Application) {
    assert!(
        lucid_rust::validation::validate(ImportOrder { buyer: String::new() })
            .await
            .is_err()
    );
    let input = lucid_rust::validation::validate(ImportOrder { buyer: "Ada".into() })
        .await
        .unwrap();
    assert_eq!(input.buyer, "Ada");
}

#[test]
fn service_translations_use_the_requested_locale_and_fallback() {
    use lucid_rust::localization::Catalog;

    let catalog = Catalog::new(laravel::embed!("tests/fixtures/lang"), "en");
    assert_eq!(
        catalog.get("uk", "messages.welcome").unwrap().as_deref(),
        Some("Вітаємо")
    );
    assert_eq!(
        catalog.get("uk", "messages.order.created").unwrap().as_deref(),
        Some("Order created")
    );
    assert_eq!(catalog.get("uk", "messages.unknown").unwrap(), None);
}

#[laravel::input]
#[validate(anyone)]
struct QuoteRequest {
    count: u32,
    warehouse: String,
    #[serde(default = "standard_note")]
    note: Option<String>,
    #[serde(default = "standard_currency")]
    currency: String,
}

fn standard_note() -> Option<String> {
    Some("default".into())
}

fn standard_currency() -> String {
    "UAH".into()
}

impl Unit for QuoteRequest {
    type Kind = Feature;
    type Output = serde_json::Value;

    async fn handle(self) -> Self::Output {
        json!({
            "count": self.count,
            "warehouse": self.warehouse,
            "note": self.note,
            "currency": self.currency,
        })
    }
}

#[laravel::test(app = create)]
async fn marshals_query_body_overrides_and_defaults(app: Application) {
    app.post("/quote?count=3&currency=EUR&warehouse=query")
        .json(json!({ "count": 7, "warehouse": "body", "note": null }))
        .await
        .assert_ok()
        .assert_json(json!({ "count": 7, "warehouse": "server", "note": null, "currency": "EUR" }));
    app.post("/quote?count=3")
        .form([("warehouse", "client")])
        .await
        .assert_ok()
        .assert_json(json!({ "count": 3, "warehouse": "server", "note": "default", "currency": "UAH" }));
    app.post("/quote").json(json!({})).await.assert_status(422);
}

struct PriceBook(u32);
struct PriceWithDependency {
    count: u32,
    prices: laravel::container::Inject<PriceBook>,
}

impl Unit for PriceWithDependency {
    type Kind = Job;
    type Output = u32;

    async fn handle(self) -> Self::Output {
        self.count * self.prices.0
    }
}

impl FromArguments for PriceWithDependency {
    async fn from_arguments(arguments: Arguments) -> laravel::Result<Self> {
        #[derive(serde::Deserialize)]
        struct Named {
            count: u32,
        }

        let named = marshal::<Named>(arguments)?;
        let prices = laravel::container::resolve::<PriceBook>().await?;
        Ok(Self {
            count: named.count,
            prices,
        })
    }
}

#[laravel::test(app = create)]
async fn resolves_container_services_when_constructing_units(_app: Application) -> laravel::Result<()> {
    let args = Arguments::from_iter([("count".into(), 3.into()), ("prices".into(), 999.into())]);
    assert_eq!(run_with::<PriceWithDependency>(args).await?, 36);
    Ok(())
}

struct Invoice(u32);

impl Invoice {
    fn tax(&self, subtotal: u32) -> u32 {
        method(self, "tax", subtotal, |price| price / 10)
    }

    async fn subtotal(&self) -> u32 {
        method_async(self, "subtotal", (), async |()| self.0 * 20).await
    }
}

impl Unit for Invoice {
    type Kind = Operation;
    type Output = u32;

    async fn handle(self) -> Self::Output {
        let subtotal = self.subtotal().await;
        subtotal + self.tax(subtotal)
    }
}

#[tokio::test]
async fn mocks_methods_independently_and_can_block_unit_dispatch() {
    let mut mocks = UnitMocks::default();
    mocks.expect_method::<Invoice, u32, u32>("tax", 1, |unit, price| unit.0 == 2 && *price == 40, |_, _| 9);
    mocks.expect_dispatch::<FindPrice>(1, |job| job.0 == 17);
    mocks.forbid::<QuoteOrder>();

    mocks
        .scope(async {
            assert_eq!(run(Invoice(2)).await, 49);
            assert_eq!(run(FindPrice(17)).await, 0);
        })
        .await;
    mocks.assert_satisfied();
    assert_eq!(run(Invoice(2)).await, 44);
}

#[laravel::test(app = create)]
async fn serves_php_json_encoding_over_http(app: Application) {
    let response = app.get("/php-json").await;
    response.assert_ok().assert_header("content-type", "application/json");
    assert_eq!(response.text(), r#"{"data":["\u003C",1],"status":200}"#);
    assert_eq!(response.json(), json!({ "data": ["<", 1], "status": 200 }));
}

#[laravel::input]
#[validate(anyone)]
struct InvoiceUpload {
    #[validate(required)]
    owner: String,
    #[validate(required)]
    file: UploadedFile,
}

#[laravel::test(app = create)]
async fn validated_request_arguments_keep_multipart_uploads(app: Application) {
    let attachment = laravel::http::client::Attachment::from_data(b"invoice".to_vec(), "invoice.txt");
    app.post("/attachment?owner=query")
        .form([("owner", "form")])
        .attach("file", attachment)
        .await
        .assert_ok()
        .assert_json(json!({ "owner": "server", "bytes": 7 }));
}
