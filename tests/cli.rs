#![cfg(feature = "cli")]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const LUCID: &str = env!("CARGO_BIN_EXE_lucid");

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(root.path().join("src/lib.rs"), "pub fn existing() {}\n").unwrap();
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    root
}

fn command(root: &Path, args: &[&str]) -> Output {
    Command::new(LUCID).arg("--root").arg(root).args(args).output().unwrap()
}

fn run(root: &Path, args: &[&str]) -> String {
    let output = command(root, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn micro_units_can_be_generated_listed_described_and_deleted() {
    let root = fixture();
    let root = root.path();
    run(root, &["init:micro"]);
    run(root, &["init:micro"]);
    run(root, &["src:name", "payments-app"]);
    let source = fs::read_to_string(root.join("src/lib.rs")).unwrap();
    assert_eq!(source.matches("pub mod features;").count(), 1);
    assert!(source.contains("pub fn existing()"));
    assert!(
        fs::read_to_string(root.join("Cargo.toml"))
            .unwrap()
            .contains("name = \"payments-app\"")
    );

    run(root, &["make:feature", "Wallet/ChargeFeature"]);
    run(root, &["make:job", "ChargeCard", "billing", "--queue"]);
    run(
        root,
        &[
            "make:operation",
            "charge_wallet",
            "--job",
            "crate::domains::billing::jobs::charge_card::ChargeCardJob",
        ],
    );
    run(root, &["make:request", "charge", "billing"]);
    run(root, &["make:model", "payment"]);
    run(root, &["make:policy", "payment"]);
    run(root, &["make:controller", "payment", "--resource"]);

    let feature = root.join("src/features/wallet/charge.rs");
    let source = fs::read_to_string(&feature).unwrap().replace(
        "        Ok(())",
        "        lucid_rust::run(ChargeCardJob).await?;\n        Ok(())",
    );
    fs::write(&feature, source).unwrap();
    assert!(run(root, &["list:features"]).contains("wallet/charge.rs"));
    assert!(run(root, &["describe:feature", "wallet/charge"]).contains("run ChargeCardJob"));
    assert!(!command(root, &["make:feature", "wallet/charge"]).status.success());

    run(root, &["delete:feature", "wallet/charge"]);
    run(root, &["delete:job", "charge_card", "billing"]);
    run(root, &["delete:operation", "charge_wallet"]);
    run(root, &["delete:request", "charge", "billing"]);
    run(root, &["delete:model", "payment"]);
    run(root, &["delete:policy", "payment"]);
    assert!(!feature.exists());
    assert_eq!(run(root, &["list:features"]), "");
}

#[test]
fn monolith_scaffolds_isolated_services_and_scoped_units() {
    let root = fixture();
    let root = root.path();
    run(root, &["init:monolith", "OrderDispatch"]);
    run(root, &["make:service", "billing"]);
    run(root, &["make:feature", "show", "OrderDispatch"]);
    run(root, &["make:operation", "plan", "OrderDispatch", "--queue"]);
    run(root, &["make:controller", "order", "OrderDispatch"]);
    assert_eq!(run(root, &["list:services"]), "billing\norder_dispatch\n");
    assert!(run(root, &["list:features", "OrderDispatch"]).contains("services/order_dispatch/features/show.rs"));
    assert!(
        root.join("src/services/order_dispatch/resources/views/welcome.html")
            .is_file()
    );

    run(root, &["delete:service", "OrderDispatch", "--force"]);
    assert!(!root.join("src/services/order_dispatch").exists());
    assert_eq!(run(root, &["list:services"]), "billing\n");
    assert!(!command(root, &["make:feature", "../escape"]).status.success());
}

#[cfg(unix)]
#[test]
fn new_uses_the_rust_installer_and_adds_lucid() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let installer = root.path().join("laravel-test");
    fs::write(
        &installer,
        r#"#!/bin/sh
set -eu
[ "$1" = new ] && [ "$2" = --rust ]
mkdir -p "$3/src"
touch "$3/src/lib.rs"
printf '[package]\nname = "starter"\nversion = "0.1.0"\n' > "$3/Cargo.toml"
"#,
    )
    .unwrap();
    fs::set_permissions(&installer, fs::Permissions::from_mode(0o700)).unwrap();
    run(
        root.path(),
        &[
            "new",
            "test-app",
            "--installer",
            installer.to_str().unwrap(),
            "--monolith",
        ],
    );
    let app = root.path().join("test-app");
    assert!(app.join("src/services/mod.rs").exists());
    let manifest = fs::read_to_string(app.join("Cargo.toml"))
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    let dependencies = manifest["dependencies"].as_table_like().unwrap();
    let lucid = dependencies.get("laravel-lucid-rust").unwrap();
    assert_eq!(lucid["version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    assert!(lucid.get("package").is_none());
    assert!(dependencies.get("lucid-rust").is_none());

    let unnamed = root.path().join("in-place-app");
    fs::create_dir(&unnamed).unwrap();
    run(&unnamed, &["new", "--installer", installer.to_str().unwrap()]);
    assert!(unnamed.join("src/features/mod.rs").is_file());
    assert!(
        fs::read_to_string(unnamed.join("Cargo.toml"))
            .unwrap()
            .contains("in-place-app")
    );
    assert!(
        !command(&unnamed, &["new", "--installer", installer.to_str().unwrap()])
            .status
            .success()
    );
}
