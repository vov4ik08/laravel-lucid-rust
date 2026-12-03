use heck::{ToSnakeCase, ToUpperCamelCase};
use syn::visit::{self, Visit};
use syn::{Expr, ExprCall, ExprPath, Item, Type};

use crate::{Result, project::identifier};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Feature,
    Job,
    Operation,
    Controller,
    Model,
    Policy,
    Request,
}

impl Kind {
    pub(super) fn modules(self, name: &str, scope: Option<&str>) -> Result<Vec<String>> {
        let mut modules = Vec::new();
        let directories: &[&str] = match self {
            Self::Feature => &["features"],
            Self::Operation => &["operations"],
            Self::Controller => &["http", "handlers"],
            Self::Job | Self::Request => {
                modules.extend(["domains".into(), identifier(scope.ok_or("a domain is required")?)?]);
                if matches!(self, Self::Job) {
                    &["jobs"]
                } else {
                    &["requests"]
                }
            }
            Self::Model => &["models"],
            Self::Policy => &["policies"],
        };
        if let Some(service) = scope
            && matches!(self, Self::Feature | Self::Operation | Self::Controller)
        {
            modules.extend(["services".into(), identifier(service)?]);
        }
        modules.extend(directories.iter().map(|directory| (*directory).into()));

        let parts: Vec<_> = name.split('/').collect();
        let (leaf, parents) = parts.split_last().ok_or("a name is required")?;
        for part in parents {
            modules.push(identifier(part)?);
        }
        let leaf = leaf.strip_suffix(".rs").unwrap_or(leaf);
        let snake = leaf.to_snake_case();
        let suffix = match self {
            Self::Feature => "_feature",
            Self::Job => "_job",
            Self::Operation => "_operation",
            Self::Controller => "_controller",
            Self::Policy => "_policy",
            Self::Request => "_request",
            Self::Model => "",
        };
        modules.push(identifier(
            snake
                .strip_suffix(suffix)
                .filter(|base| !base.is_empty())
                .unwrap_or(leaf),
        )?);
        Ok(modules)
    }

    pub(super) fn source(self, name: &str, option: bool, jobs: &[String]) -> Result<String> {
        let name = name.to_upper_camel_case();
        match self {
            Self::Feature => unit(&name, "Feature", false, jobs),
            Self::Job => unit(&name, "Job", option, jobs),
            Self::Operation => unit(&name, "Operation", option, jobs),
            Self::Controller => Ok(controller(option)),
            Self::Model => Ok(format!(
                "use laravel::model::model;\n\n#[model]\npub struct {name} {{\n    pub id: i64,\n}}\n",
            )),
            Self::Policy => Ok(format!(
                "use laravel::auth::policy;\n\npub struct {name}Policy;\n\n#[policy]\nimpl {name}Policy {{\n    pub fn view_any(user: &crate::models::User) -> bool {{\n        let _ = user;\n        false\n    }}\n}}\n",
            )),
            Self::Request => Ok(format!(
                "#[laravel::input]\n#[validate(anyone)]\npub struct {name}Request {{\n    #[validate(required)]\n    pub name: String,\n}}\n",
            )),
        }
    }
}

fn controller(resource: bool) -> String {
    let actions: &[&str] = if resource {
        &["index", "create", "store", "show", "edit", "update", "destroy"]
    } else {
        &["show"]
    };
    let mut source = String::from("use laravel::http::StatusCode;\n");
    for action in actions {
        source.push_str(&format!(
            "\npub async fn {action}() -> StatusCode {{\n    StatusCode::NOT_IMPLEMENTED\n}}\n",
        ));
    }
    source
}

fn unit(name: &str, role: &str, queue: bool, jobs: &[String]) -> Result<String> {
    let unit = format!("{name}{role}");
    let mut source = format!("use lucid_rust::{{{role}, Unit}};\n\n");
    if queue {
        source.push_str("use laravel::queue::{Queueable, job};\n\n#[derive(Queueable)]\n");
    }
    source.push_str(&format!("pub struct {unit};\n\n"));
    source.push_str(&format!(
        "impl Unit for {unit} {{\n    type Kind = {role};\n    type Output = laravel::Result<()>;\n\n    async fn handle(self) -> Self::Output {{\n",
    ));
    for job in jobs {
        syn::parse_str::<syn::Path>(job).map_err(|error| format!("invalid job constructor {job:?}: {error}"))?;
        source.push_str(&format!("        lucid_rust::run({job}).await?;\n"));
    }
    source.push_str("        Ok(())\n    }\n");

    if queue {
        source.push_str(
            "\n    async fn dispatch(self) -> Self::Output {\n        lucid_rust::queue::run_in_queue(self).await.map(|_| ())\n    }\n",
        );
    }
    source.push_str("}\n");

    if queue {
        source.push_str(&format!(
            "\n#[job]\nimpl {unit} {{\n    async fn handle(self) -> laravel::Result<()> {{\n        Unit::handle(self).await\n    }}\n}}\n",
        ));
    }

    let test_name = name.to_snake_case();
    source.push_str(&format!(
        "\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[tokio::test]\n    async fn runs_{test_name}() -> laravel::Result<()> {{\n",
    ));
    if jobs.is_empty() {
        source.push_str(&format!("        Unit::handle({unit}).await\n"));
    } else {
        source.push_str(&format!(
            "        let app = crate::testing::create();\n        app.scope(async || {{\n            let _queue = laravel::queue::fake();\n            Unit::handle({unit}).await\n        }}).await\n",
        ));
    }
    source.push_str("    }\n}\n");
    Ok(source)
}

pub(super) fn feature_names(source: &str) -> Result<Vec<String>> {
    let tree = syn::parse_file(source)?;
    Ok(tree
        .items
        .into_iter()
        .filter_map(|item| {
            let Item::Impl(item) = item else { return None };
            let (_, role, _) = item.trait_.as_ref()?;
            if role.segments.last()?.ident != "Unit" {
                return None;
            }
            let Type::Path(unit) = item.self_ty.as_ref() else {
                return None;
            };
            let is_feature = item.items.iter().any(|item| {
                matches!(item, syn::ImplItem::Type(associated) if associated.ident == "Kind"
                && matches!(&associated.ty, Type::Path(path)
                    if path.path.segments.last().is_some_and(|segment| segment.ident == "Feature")))
            });
            is_feature.then(|| unit.path.segments.last().unwrap().ident.to_string())
        })
        .collect())
}

pub(super) fn dispatches(source: &str, feature: &str) -> Result<Vec<String>> {
    let tree = syn::parse_file(source)?;
    let mut visitor = Dispatches::default();
    for item in &tree.items {
        if let Item::Impl(item) = item
            && matches!(item.self_ty.as_ref(), Type::Path(path)
                if path.path.segments.last().is_some_and(|segment| segment.ident == feature))
        {
            visitor.visit_item_impl(item);
        }
    }
    Ok(visitor.calls)
}

#[derive(Default)]
struct Dispatches {
    calls: Vec<String>,
}

impl<'ast> Visit<'ast> for Dispatches {
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(function) = call.func.as_ref()
            && let Some(name) = function.path.segments.last()
            && matches!(
                name.ident.to_string().as_str(),
                "run" | "run_mockable" | "run_in_queue" | "run_on_queue"
            )
            && let Some(unit) = call.args.first()
        {
            self.calls.push(format!("{} {}", name.ident, unit_name(unit)));
        }
        visit::visit_expr_call(self, call);
    }
}

fn unit_name(unit: &Expr) -> String {
    let path = match unit {
        Expr::Struct(unit) => Some(&unit.path),
        Expr::Path(unit) => Some(&unit.path),
        Expr::Call(ExprCall { func, .. }) => match func.as_ref() {
            Expr::Path(ExprPath { path, .. }) => Some(path),
            _ => None,
        },
        _ => None,
    };
    path.map(|path| {
        path.segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>()
            .join("::")
    })
    .unwrap_or_else(|| "<dynamic>".into())
}
