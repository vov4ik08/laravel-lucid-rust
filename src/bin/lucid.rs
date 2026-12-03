use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode};

use clap::{Args, Parser, Subcommand};
use heck::ToKebabCase;

#[path = "lucid/project.rs"]
mod project;
#[path = "lucid/scaffold.rs"]
mod scaffold;

use project::Project;
use scaffold::Kind;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(name = "lucid", version, about = "Scaffold and inspect Laravel for Rust projects")]
struct Cli {
    /// Project directory. Defaults to the nearest Cargo project.
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create an application with the Laravel for Rust installer.
    New {
        name: Option<String>,
        #[arg(long)]
        monolith: bool,
        #[arg(long)]
        installer: Option<PathBuf>,
        /// Use a local Laravel Lucid Rust checkout in the generated manifest.
        #[arg(long)]
        lucid_path: Option<PathBuf>,
    },
    /// Initialize a standalone service layout.
    #[command(name = "init:micro")]
    InitMicro,
    /// Initialize a monolith with an optional first service.
    #[command(name = "init:monolith")]
    InitMonolith { service: Option<String> },
    /// Change the Cargo package name.
    #[command(name = "src:name")]
    SourceName { name: String },
    /// Generate a service provider, routes, and resources.
    #[command(name = "make:service")]
    MakeService { name: String },
    /// Delete a service and its source files.
    #[command(name = "delete:service")]
    DeleteService {
        name: String,
        #[arg(long)]
        force: bool,
    },
    /// List services.
    #[command(name = "list:services")]
    ListServices,
    /// List feature source files.
    #[command(name = "list:features")]
    ListFeatures { service: Option<String> },
    /// Show the dispatches used by a feature.
    #[command(name = "describe:feature")]
    DescribeFeature {
        name: String,
        #[arg(long)]
        service: Option<String>,
    },
    /// Generate a feature and its unit test.
    #[command(name = "make:feature")]
    MakeFeature(Scoped),
    /// Delete a feature module.
    #[command(name = "delete:feature")]
    DeleteFeature(Scoped),
    /// Generate a job in a domain.
    #[command(name = "make:job")]
    MakeJob {
        name: String,
        domain: String,
        #[arg(long, short = 'Q')]
        queue: bool,
    },
    /// Delete a job module.
    #[command(name = "delete:job")]
    DeleteJob { name: String, domain: String },
    /// Generate an operation and its unit test.
    #[command(name = "make:operation")]
    MakeOperation {
        #[command(flatten)]
        target: Scoped,
        #[arg(long, short = 'Q')]
        queue: bool,
        /// Job constructors, such as crate::domains::orders::jobs::reserve::ReserveJob.
        #[arg(long = "job", value_name = "PATH")]
        jobs: Vec<String>,
    },
    /// Delete an operation module.
    #[command(name = "delete:operation")]
    DeleteOperation(Scoped),
    /// Generate Laravel HTTP handlers.
    #[command(name = "make:controller")]
    MakeController {
        #[command(flatten)]
        target: Scoped,
        #[arg(long)]
        resource: bool,
    },
    /// Generate a Laravel model.
    #[command(name = "make:model")]
    MakeModel { name: String },
    /// Delete a model module.
    #[command(name = "delete:model")]
    DeleteModel { name: String },
    /// Generate an authorization policy.
    #[command(name = "make:policy")]
    MakePolicy { name: String },
    /// Delete a policy module.
    #[command(name = "delete:policy")]
    DeletePolicy { name: String },
    /// Generate a validated request in a domain.
    #[command(name = "make:request")]
    MakeRequest { name: String, domain: String },
    /// Delete a request module.
    #[command(name = "delete:request")]
    DeleteRequest { name: String, domain: String },
    /// Generate a Laravel database migration.
    #[command(name = "make:migration")]
    MakeMigration {
        #[command(flatten)]
        target: Scoped,
        #[arg(long, conflicts_with = "table")]
        create: Option<String>,
        #[arg(long)]
        table: Option<String>,
    },
}

#[derive(Args)]
struct Scoped {
    name: String,
    service: Option<String>,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lucid: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    if let Command::New {
        name,
        monolith,
        installer,
        lucid_path,
    } = cli.command
    {
        return new_application(cli.root.as_deref(), name.as_deref(), monolith, installer, lucid_path);
    }

    let project = Project::open(cli.root.as_deref())?;
    let inspect = matches!(
        cli.command,
        Command::ListServices | Command::ListFeatures { .. } | Command::DescribeFeature { .. }
    );
    let _lock = project.lock(inspect)?;

    match cli.command {
        Command::New { .. } => unreachable!(),
        Command::InitMicro => project.init(false)?,
        Command::InitMonolith { service } => {
            project.init(true)?;
            if let Some(service) = service {
                project.make_service(&service)?;
            }
        }
        Command::SourceName { name } => project.source_name(&name)?,
        Command::MakeService { name } => project.make_service(&name)?,
        Command::DeleteService { name, force } => project.delete_service(&name, force)?,
        Command::ListServices => {
            for service in project.services()? {
                println!("{service}");
            }
        }
        Command::ListFeatures { service } => {
            for feature in project.features(service.as_deref())? {
                println!("{}", feature.display());
            }
        }
        Command::DescribeFeature { name, service } => project.describe(&name, service.as_deref())?,
        Command::MakeFeature(target) => make(&project, Kind::Feature, target, false, &[])?,
        Command::DeleteFeature(target) => delete(&project, Kind::Feature, target)?,
        Command::MakeJob { name, domain, queue } => make(&project, Kind::Job, scoped(name, domain), queue, &[])?,
        Command::DeleteJob { name, domain } => delete(&project, Kind::Job, scoped(name, domain))?,
        Command::MakeOperation { target, queue, jobs } => make(&project, Kind::Operation, target, queue, &jobs)?,
        Command::DeleteOperation(target) => delete(&project, Kind::Operation, target)?,
        Command::MakeController { target, resource } => make(&project, Kind::Controller, target, resource, &[])?,
        Command::MakeModel { name } => make(&project, Kind::Model, unscoped(name), false, &[])?,
        Command::DeleteModel { name } => delete(&project, Kind::Model, unscoped(name))?,
        Command::MakePolicy { name } => make(&project, Kind::Policy, unscoped(name), false, &[])?,
        Command::DeletePolicy { name } => delete(&project, Kind::Policy, unscoped(name))?,
        Command::MakeRequest { name, domain } => make(&project, Kind::Request, scoped(name, domain), false, &[])?,
        Command::DeleteRequest { name, domain } => delete(&project, Kind::Request, scoped(name, domain))?,
        Command::MakeMigration { target, create, table } => project.make_migration(target, create, table)?,
    }
    Ok(())
}

fn make(project: &Project, kind: Kind, target: Scoped, option: bool, jobs: &[String]) -> Result<()> {
    let path = project.generate(kind, &target, option, jobs)?;
    println!("{}", path.display());
    Ok(())
}

fn delete(project: &Project, kind: Kind, target: Scoped) -> Result<()> {
    let path = project.delete(kind, &target)?;
    println!("Deleted {}", path.display());
    Ok(())
}

fn scoped(name: String, scope: String) -> Scoped {
    Scoped {
        name,
        service: Some(scope),
    }
}

fn unscoped(name: String) -> Scoped {
    Scoped { name, service: None }
}

fn new_application(
    root: Option<&Path>,
    name: Option<&str>,
    monolith: bool,
    installer: Option<PathBuf>,
    lucid_path: Option<PathBuf>,
) -> Result<()> {
    let root = root.unwrap_or(Path::new(".")).canonicalize()?;
    let staging = if name.is_none() {
        if fs::read_dir(&root)?.next().is_some() {
            return Err("new without a name requires an empty directory".into());
        }
        Some(tempfile::tempdir_in(&root)?)
    } else {
        None
    };
    let implicit_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .map(ToKebabCase::to_kebab_case)
        .filter(|name| project::identifier(name).is_ok())
        .unwrap_or_else(|| "app".into());
    let name = name.unwrap_or(&implicit_name);
    project::identifier(name)?;
    let installer_root = staging.as_ref().map_or(root.as_path(), tempfile::TempDir::path);
    let destination = installer_root.join(name);
    if destination.symlink_metadata().is_ok() {
        return Err(format!("{} already exists", destination.display()).into());
    }
    let executable = installer
        .or_else(|| std::env::var_os("LUCID_LARAVEL").map(PathBuf::from))
        .or_else(|| {
            let path = PathBuf::from(std::env::var_os("HOME")?).join(".laravel/bin/laravel");
            path.is_file().then_some(path)
        })
        .unwrap_or_else(|| PathBuf::from("laravel"));
    let lucid_path = lucid_path.map(|path| path.canonicalize()).transpose()?;
    let status = Process::new(executable)
        .current_dir(installer_root)
        .args(["new", "--rust", name])
        .status()?;
    if !status.success() {
        return Err(format!("Laravel installer exited with {status}").into());
    }

    let project = Project::open(Some(&destination))?;
    let lock = project.lock(false)?;
    project.install_dependency(lucid_path.as_deref())?;
    project.init(monolith)?;
    project.source_name(name)?;
    drop(lock);
    if let Some(staging) = staging {
        move_application(staging, &destination, &root)?;
    }
    Ok(())
}

fn move_application(staging: tempfile::TempDir, source: &Path, destination: &Path) -> Result<()> {
    let entries = fs::read_dir(source)?.collect::<std::io::Result<Vec<_>>>()?;
    let mut moved = Vec::new();
    for entry in entries {
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let result = if to.symlink_metadata().is_ok() {
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} already exists", to.display()),
            ))
        } else {
            fs::rename(&from, &to)
        };

        if let Err(error) = result {
            for (from, to) in moved.into_iter().rev() {
                if let Err(rollback) = fs::rename(to, from) {
                    let staging = staging.keep();
                    return Err(format!(
                        "{error}; rollback failed: {rollback}; recover from {}",
                        staging.display()
                    )
                    .into());
                }
            }
            return Err(error.into());
        }
        moved.push((from, to));
    }
    Ok(())
}
