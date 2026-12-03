use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use heck::{ToSnakeCase, ToUpperCamelCase};
use syn::Item;
use toml_edit::{DocumentMut, InlineTable, value};

use crate::{
    Result, Scoped,
    scaffold::{self, Kind},
};

pub(super) struct Project {
    root: PathBuf,
}

impl Project {
    pub(super) fn open(root: Option<&Path>) -> Result<Self> {
        let root = match root {
            Some(root) => root.canonicalize()?,
            None => std::env::current_dir()?
                .ancestors()
                .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("src/lib.rs").is_file())
                .ok_or("could not locate a project with Cargo.toml and src/lib.rs")?
                .to_owned(),
        };
        let project = Self { root };
        for file in ["Cargo.toml", "src/lib.rs"] {
            if !project.path(Path::new(file))?.is_file() {
                return Err(format!("missing {file} in {}", project.root.display()).into());
            }
        }
        Ok(project)
    }

    pub(super) fn lock(&self, shared: bool) -> Result<File> {
        let manifest = self.path(Path::new("Cargo.toml"))?;
        let file = OpenOptions::new().read(true).write(!shared).open(manifest)?;
        if shared {
            file.lock_shared()?;
        } else {
            file.lock()?;
        }
        Ok(file)
    }

    pub(super) fn init(&self, monolith: bool) -> Result<()> {
        let modules: &[&str] = if monolith {
            &["domains", "services", "models", "policies"]
        } else {
            &[
                "domains",
                "features",
                "operations",
                "models",
                "policies",
                "http/handlers",
            ]
        };
        for module in modules {
            self.ensure_module(&module.split('/').map(str::to_owned).collect::<Vec<_>>())?;
        }
        for directory in ["database/migrations", "resources/views", "tests"] {
            fs::create_dir_all(self.path(Path::new(directory))?)?;
        }
        Ok(())
    }

    pub(super) fn source_name(&self, name: &str) -> Result<()> {
        if name.is_empty()
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(format!("invalid Cargo package name {name:?}").into());
        }
        let path = self.path(Path::new("Cargo.toml"))?;
        let mut manifest = fs::read_to_string(&path)?.parse::<DocumentMut>()?;
        if !manifest["package"].is_table() {
            return Err("Cargo.toml requires a [package] table".into());
        }
        manifest["package"]["name"] = value(name);
        if manifest.get("lib").and_then(|lib| lib.get("name")).is_none() {
            manifest["lib"]["name"] = value("app");
        }
        fs::write(path, manifest.to_string())?;
        Ok(())
    }

    pub(super) fn install_dependency(&self, local: Option<&Path>) -> Result<()> {
        let path = self.path(Path::new("Cargo.toml"))?;
        let mut manifest = fs::read_to_string(&path)?.parse::<DocumentMut>()?;
        if manifest
            .get("dependencies")
            .and_then(|deps| deps.get("lucid-rust"))
            .is_none()
        {
            let mut dependency = InlineTable::new();
            dependency.insert("package", env!("CARGO_PKG_NAME").into());
            dependency.insert("version", env!("CARGO_PKG_VERSION").into());
            dependency.insert("default-features", false.into());
            let mut features = toml_edit::Array::new();
            features.push("laravel");
            dependency.insert("features", toml_edit::Value::Array(features));
            if let Some(local) = local {
                dependency.insert("path", local.to_str().ok_or("non-UTF-8 Lucid checkout path")?.into());
            }
            manifest["dependencies"]["lucid-rust"] = value(dependency);
            fs::write(path, manifest.to_string())?;
        }
        Ok(())
    }

    pub(super) fn make_service(&self, name: &str) -> Result<()> {
        let service = identifier(name)?;
        let modules = vec!["services".into(), service.clone()];
        let directory = self.directory(&modules)?;
        let existing = self.module_file(&modules)?;
        if directory.exists() || existing.exists() {
            return Err(format!("service {service} already exists").into());
        }

        let name = service.to_upper_camel_case();
        let provider = format!(
            "use laravel::{{container::Registrar, foundation::ServiceProvider}};\nuse lucid_rust::localization::Catalog;\n\npub const TRANSLATIONS: Catalog = Catalog::new(laravel::embed!(\"src/services/{service}/resources/lang\"), \"en\");\n\npub struct {name}ServiceProvider;\n\nimpl ServiceProvider for {name}ServiceProvider {{\n    fn register(&self, app: &mut Registrar) {{\n        app.routing().web(routes::web).api(routes::api);\n        app.views().namespace(\"{service}\", laravel::embed!(\"src/services/{service}/resources/views\"));\n        app.migrations().add(laravel::db::migrations!(\"src/services/{service}/database/migrations\"));\n    }}\n}}\n",
        );
        write_new(&existing, &provider)?;
        for suffix in ["features", "operations", "http/handlers", "commands"] {
            let mut path = modules.clone();
            path.extend(suffix.split('/').map(str::to_owned));
            self.ensure_module(&path)?;
        }
        let mut route_modules = modules;
        route_modules.push("routes".into());
        self.ensure_module(&route_modules)?;
        let routes = self.module_file(&route_modules)?;
        let route_prefix = service.replace('_', "-");
        fs::write(
            routes,
            format!(
                "use laravel::{{broadcast::Channels, prelude::Router}};\n\npub fn web(route: &mut Router) {{\n    route.prefix(\"/{route_prefix}\").group(|route| {{\n        route.view(\"/\", \"{service}::welcome\");\n    }});\n}}\n\npub fn api(route: &mut Router) {{\n    route.prefix(\"/{route_prefix}\").group(|route| {{\n        route.get(\"/\", async || laravel::http::Json(serde_json::json!({{\"path\": \"/api/{route_prefix}\"}})));\n    }});\n}}\n\npub fn channels(_channels: &mut Channels) {{}}\n",
            ),
        )?;
        let view = directory.join("resources/views/welcome.html");
        write_new(
            &view,
            &format!("<!doctype html>\n<html lang=\"en\"><title>{name}</title><h1>{name}</h1></html>\n"),
        )?;
        write_new(&directory.join("database/migrations/.gitkeep"), "")?;
        write_new(
            &directory.join("resources/lang/en/messages.json"),
            &format!("{{\n  \"welcome\": \"Welcome to {name}\"\n}}\n"),
        )?;
        println!(
            "Register with .with_providers(|providers| providers.add(crate::services::{service}::{name}ServiceProvider))"
        );
        println!("Add crate::services::{service}::routes::channels to the application's broadcast channel callback.");
        Ok(())
    }

    pub(super) fn delete_service(&self, name: &str, force: bool) -> Result<()> {
        let service = identifier(name)?;
        let parent = vec!["services".into()];
        let modules = vec!["services".into(), service.clone()];
        let directory = self.directory(&modules)?;
        let module = self.module_file(&modules)?;
        if !directory.is_dir() && !module.is_file() {
            return Err(format!("service {service} was not found").into());
        }
        if !force {
            eprint!("Delete service {service} and all its files? [y/N] ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
                return Ok(());
            }
        }

        self.unregister(&parent, &service)?;
        if directory.is_dir() {
            fs::remove_dir_all(directory)?;
        }
        if module.is_file() {
            fs::remove_file(module)?;
        }
        Ok(())
    }

    pub(super) fn services(&self) -> Result<Vec<String>> {
        let directory = self.path(Path::new("src/services"))?;
        let mut services = Vec::new();
        if directory.is_dir() {
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let path = entry.path();
                let name = if kind.is_dir() {
                    path.file_name()
                } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
                    path.file_stem().filter(|name| *name != "mod")
                } else {
                    None
                };

                if let Some(name) = name.and_then(|name| name.to_str()) {
                    services.push(name.to_owned());
                }
            }
        }
        services.sort_unstable();
        services.dedup();
        Ok(services)
    }

    pub(super) fn features(&self, service: Option<&str>) -> Result<Vec<PathBuf>> {
        let mut roots = Vec::new();
        if let Some(service) = service {
            roots.push(
                PathBuf::from("src/services")
                    .join(identifier(service)?)
                    .join("features"),
            );
        } else {
            roots.extend([PathBuf::from("src/features"), PathBuf::from("src/actions")]);
            for service in self.services()? {
                roots.push(PathBuf::from("src/services").join(service).join("features"));
            }
        }
        let mut features = Vec::new();
        for path in roots {
            let path = self.path(&path)?;
            for path in sources(&path)? {
                if !scaffold::feature_names(&fs::read_to_string(&path)?)?.is_empty() {
                    features.push(path.strip_prefix(&self.root)?.to_path_buf());
                }
            }
        }
        features.sort_unstable();
        Ok(features)
    }

    pub(super) fn describe(&self, name: &str, service: Option<&str>) -> Result<()> {
        let expected = Kind::Feature.modules(name, service)?;
        let leaf = expected.last().unwrap();
        let suffix = expected
            .iter()
            .skip(if service.is_some() { 3 } else { 1 })
            .collect::<PathBuf>();
        let mut matches = Vec::new();
        for path in self.features(service)? {
            let source = fs::read_to_string(self.path(&path)?)?;
            for feature in scaffold::feature_names(&source)? {
                let actual = feature.to_snake_case();
                let actual = actual.strip_suffix("_feature").unwrap_or(&actual);
                let path_matches = path.with_extension("").ends_with(&suffix);
                if path_matches || (!name.contains('/') && actual == leaf) {
                    let calls = scaffold::dispatches(&source, &feature)?;
                    matches.push((path.clone(), feature, calls));
                }
            }
        }
        match matches.as_slice() {
            [] => Err(format!("feature {name:?} was not found").into()),
            [(path, feature, calls)] => {
                println!("{feature} ({})", path.display());
                for call in calls {
                    println!("  {call}");
                }
                Ok(())
            }
            _ => Err(format!("feature {name:?} is ambiguous; specify a service or full feature path").into()),
        }
    }

    pub(super) fn generate(&self, kind: Kind, target: &Scoped, option: bool, jobs: &[String]) -> Result<PathBuf> {
        let modules = kind.modules(&target.name, target.service.as_deref())?;
        let name = modules.last().unwrap();
        let source = kind.source(name, option, jobs)?;
        syn::parse_file(&source)?;
        let directory = self.directory(&modules)?;
        let file = directory.with_extension("rs");
        if self.module_file(&modules)?.exists() || directory.exists() {
            return Err(format!("module {} already exists", modules.join("::")).into());
        }
        write_new(&file, &source)?;
        if let Err(error) = self.ensure_module(&modules) {
            fs::remove_file(&file)?;
            return Err(error);
        }
        Ok(file)
    }

    pub(super) fn delete(&self, kind: Kind, target: &Scoped) -> Result<PathBuf> {
        let modules = kind.modules(&target.name, target.service.as_deref())?;
        let (name, parents) = modules.split_last().unwrap();
        let file = self.module_file(&modules)?;
        if !file.is_file() {
            return Err(format!("{} does not exist", file.display()).into());
        }
        let directory = self.directory(&modules)?;
        if directory.is_dir()
            && fs::read_dir(&directory)?
                .filter_map(std::result::Result::ok)
                .any(|entry| entry.path() != file)
        {
            return Err("module has children; remove the child modules first".into());
        }
        self.unregister(parents, name)?;
        if let Err(error) = fs::remove_file(&file) {
            self.ensure_module(&modules)?;
            return Err(error.into());
        }
        if directory.is_dir() {
            fs::remove_dir(directory)?;
        }
        Ok(file)
    }

    pub(super) fn make_migration(&self, target: Scoped, create: Option<String>, table: Option<String>) -> Result<()> {
        let name = identifier(&target.name)?;
        let service_directory = target
            .service
            .as_deref()
            .map(|service| {
                identifier(service)
                    .and_then(|service| self.path(&Path::new("src/services").join(service).join("database/migrations")))
            })
            .transpose()?;

        if let Some(directory) = &service_directory
            && !directory.is_dir()
        {
            return Err(format!("service migration directory {} is missing", directory.display()).into());
        }

        let mut command = Command::new("cargo");
        command
            .current_dir(&self.root)
            .args(["run", "--quiet", "--", "make:migration", &name]);
        if let Some(table) = create {
            command.args(["--create", &identifier(&table)?]);
        }
        if let Some(table) = table {
            command.args(["--table", &identifier(&table)?]);
        }

        let Some(directory) = service_directory else {
            let status = command.status()?;
            return if status.success() {
                Ok(())
            } else {
                Err(format!("make:migration exited with {status}").into())
            };
        };

        let migration_root = self.path(Path::new("database/migrations"))?;
        let before = matching_migrations(&migration_root, &name)?;
        let output = command.output()?;
        if !output.status.success() {
            io::stderr().write_all(&output.stderr)?;
            io::stdout().write_all(&output.stdout)?;
            return Err(format!("make:migration exited with {}", output.status).into());
        }
        let after = matching_migrations(&migration_root, &name)?;
        let mut generated = after.difference(&before);
        let source = generated
            .next()
            .ok_or("Laravel did not create the expected migration")?;
        if generated.next().is_some() {
            return Err(
                "multiple matching migrations were generated; use the shared migration files to recover".into(),
            );
        }

        let destination = directory.join(source.file_name().ok_or("migration is missing a filename")?);
        if destination.symlink_metadata().is_ok() {
            return Err(format!(
                "{} already exists; Laravel generated {}",
                destination.display(),
                source.display()
            )
            .into());
        }

        let service = identifier(target.service.as_deref().unwrap())?;
        let provider = self.module_file(&["services".into(), service])?;
        fs::rename(source, &destination)?;
        // Force Laravel's compile-time migrations macro to scan the service again.
        let touch = File::open(provider).and_then(|file| file.set_modified(std::time::SystemTime::now()));
        if let Err(error) = touch {
            fs::rename(&destination, source)?;
            return Err(error.into());
        }
        println!("Migration created at {}", destination.display());
        Ok(())
    }

    fn ensure_module(&self, modules: &[String]) -> Result<()> {
        for (index, name) in modules.iter().enumerate() {
            let parent = self.module_file(&modules[..index])?;
            let child = self.module_file(&modules[..=index])?;
            if !child.is_file() {
                write_new(&child, "")?;
            }

            let source = fs::read_to_string(&parent)?;
            if let Some(item) = module(&source, name)? {
                if item.content.is_some() || item.attrs.iter().any(|attr| attr.path().is_ident("path")) {
                    return Err(format!(
                        "{name} already has an inline or redirected declaration in {}",
                        parent.display()
                    )
                    .into());
                }
                continue;
            }
            let mut output = OpenOptions::new().append(true).open(parent)?;
            let newline = if source.is_empty() || source.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            writeln!(output, "{newline}pub mod {name};")?;
        }
        Ok(())
    }

    fn unregister(&self, parents: &[String], name: &str) -> Result<()> {
        let file = self.module_file(parents)?;
        let source = fs::read_to_string(&file)?;
        if module(&source, name)?.is_none() {
            return Ok(());
        }
        let pattern = format!("mod {name};");
        let mut removed = false;
        let retained: String = source
            .split_inclusive('\n')
            .filter(|line| {
                let declaration = line.trim().strip_prefix("pub ").unwrap_or(line.trim());
                if declaration == pattern {
                    removed = true;
                    false
                } else {
                    true
                }
            })
            .collect();
        if !removed || syn::parse_file(&retained).is_err() {
            return Err(format!("cannot safely remove declaration for {name} from {}", file.display()).into());
        }
        fs::write(file, retained)?;
        Ok(())
    }

    fn module_file(&self, modules: &[String]) -> Result<PathBuf> {
        let Some((name, parents)) = modules.split_last() else {
            return self.path(Path::new("src/lib.rs"));
        };
        let parent = parents.iter().fold(PathBuf::from("src"), |path, part| path.join(part));
        let flat = self.path(&parent.join(format!("{name}.rs")))?;
        let nested = self.path(&parent.join(name).join("mod.rs"))?;
        match (flat.exists(), nested.exists()) {
            (true, true) => Err(format!("duplicate module files for {}", modules.join("::")).into()),
            (true, false) => Ok(flat),
            _ => Ok(nested),
        }
    }

    fn directory(&self, modules: &[String]) -> Result<PathBuf> {
        self.path(&modules.iter().fold(PathBuf::from("src"), |path, part| path.join(part)))
    }

    fn path(&self, path: &Path) -> Result<PathBuf> {
        let mut file = self.root.clone();
        for component in path.components() {
            let std::path::Component::Normal(segment) = component else {
                return Err(format!("invalid project path {}", path.display()).into());
            };
            file.push(segment);
            match file.symlink_metadata() {
                Ok(metadata) if metadata.is_symlink() => {
                    return Err(format!("refusing to follow symlink {}", file.display()).into());
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(file)
    }
}

pub(super) fn identifier(input: &str) -> Result<String> {
    if !input
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err(format!("invalid Rust module name {input:?}").into());
    }
    let name = input.to_snake_case();
    syn::parse_str::<syn::Ident>(&name).map_err(|_| format!("invalid Rust module name {input:?}"))?;
    Ok(name)
}

fn module(source: &str, name: &str) -> Result<Option<syn::ItemMod>> {
    Ok(syn::parse_file(source)?.items.into_iter().find_map(|item| match item {
        Item::Mod(item) if item.ident == name => Some(item),
        _ => None,
    }))
}

fn write_new(path: &Path, content: &str) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(content.as_bytes())?;
    Ok(())
}

fn matching_migrations(directory: &Path, name: &str) -> Result<BTreeSet<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error.into()),
    };
    let suffix = format!("_{name}.rs");
    let mut files = BTreeSet::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.file_name().to_str().is_some_and(|name| name.ends_with(&suffix)) {
            files.insert(entry.path());
        }
    }
    Ok(files)
}

fn sources(root: &Path) -> Result<Vec<PathBuf>> {
    if root.is_file() {
        return Ok(vec![root.to_owned()]);
    }
    let mut files = Vec::new();
    if root.is_dir() {
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                files.extend(sources(&entry.path())?);
            } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "rs") {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}
