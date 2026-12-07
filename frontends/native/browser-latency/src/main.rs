//! End-to-end browser latency, measured the way a person meets it: input sent from a
//! viewer built of the apps' own client code, through the daemon and the input devices
//! into the engine, and back as video this viewer decodes. Writes report.json and a plain
//! report.txt into --out. Exits 1 when a budget fails and 2 when it could not measure.
//!
//! Usage: kanto-browser-latency --out DIR [--trace FILE] [--sync-video PATH]
//!        [--loop-video PATH] [--profile NAME] [--label TEXT] [--no-sites]
//!        [--client app|web|phone-bridge|viewer] [--cpu NAME=PID ...] [--only typing]
//!        [--app-display DIR --app-trace FILE --injector PATH [--app-area X,Y,W,H,WW,WH]]
//! The daemon is the local one (KANTO_DATA_DIR, KANTO_DAEMON_PORT). --trace names the file
//! the daemon was started with in KANTO_BROWSER_INPUT_TRACE, for the per-stage breakdown.
//! With --app-display the checks time the desktop app running on that Wayland display
//! directory, started with KANTO_BROWSER_APP_TRACE=--app-trace: input goes into its
//! display through the kanto-browser-input program at --injector, and each answer is when
//! the app drew it. --app-area says where the app shows the page when its trace does not.
//! The app's browser panel opens a person's default profile, so --profile is not used then.
//! The web viewer is timed the same way (--client web): its Chromium's display, and a
//! trace its driver writes with the same lines.
//! --client names what is timed: the desktop app or the web viewer through their display,
//! or this tool's own viewer, which is the phone's live pipeline run here (phone-bridge).
//! --cpu names the process trees ("daemon", "app", "web") whose CPU use each load reports;
//! this tool's own is always watched. --loop-video is the video the long page plays.
//! --only typing runs just the typing check: "é ñ ж 日本 ü" into the fixture's field
//! through live input and through the agent's type action.
//!
//! `kanto-browser-latency launch --out DIR --daemon-pid PID ...` instead opens and closes
//! the browser many ways and checks each launch worked and nothing was left (launch.rs).
// The checks are long async state machines; their layouts nest deeper than the default.
#![recursion_limit = "512"]

mod app;
mod checks;
mod clock;
mod cpu;
mod daemon_log;
mod fixture;
mod launch;
mod pitch;
mod procs;
mod report;
mod viewer;

use anyhow::{bail, Context as _, Result};
use kanto_client::{local::LocalInstallation, native::NativeConnection};
use std::{path::PathBuf, process::ExitCode};

struct Args {
    out: PathBuf,
    trace: Option<PathBuf>,
    sync_video: Option<PathBuf>,
    loop_video: Option<PathBuf>,
    profile: String,
    label: String,
    sites: bool,
    app_display: Option<PathBuf>,
    app_trace: Option<PathBuf>,
    injector: Option<PathBuf>,
    app_area: Option<[i64; 6]>,
    client: Option<String>,
    cpu: Vec<cpu::Root>,
    typing_only: bool,
}

fn args() -> Result<Args> {
    let mut args = Args {
        out: PathBuf::new(),
        trace: None,
        sync_video: None,
        loop_video: None,
        profile: kanto_contracts::browser::DEFAULT_PROFILE.into(),
        label: "local".into(),
        sites: true,
        app_display: None,
        app_trace: None,
        injector: None,
        app_area: None,
        client: None,
        cpu: Vec::new(),
        typing_only: false,
    };
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        let mut value = || given.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--out" => args.out = value()?.into(),
            "--trace" => args.trace = Some(value()?.into()),
            "--sync-video" => args.sync_video = Some(value()?.into()),
            "--loop-video" => args.loop_video = Some(value()?.into()),
            "--client" => args.client = Some(value()?),
            "--cpu" => {
                let text = value()?;
                args.cpu.push(
                    cpu::Root::parse(&text)
                        .with_context(|| format!("--cpu {text} is not NAME=PID"))?,
                );
            }
            "--profile" => args.profile = value()?,
            "--label" => args.label = value()?,
            "--no-sites" => args.sites = false,
            "--only" => {
                let part = value()?;
                if part != "typing" {
                    bail!("--only {part}: only typing runs alone");
                }
                args.typing_only = true;
            }
            "--app-display" => args.app_display = Some(value()?.into()),
            "--app-trace" => args.app_trace = Some(value()?.into()),
            "--injector" => args.injector = Some(value()?.into()),
            "--app-area" => {
                let text = value()?;
                let numbers: Vec<i64> = text
                    .split(',')
                    .map(|part| part.trim().parse())
                    .collect::<Result<_, _>>()
                    .with_context(|| format!("--app-area {text} is not six numbers"))?;
                args.app_area = Some(
                    numbers
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("--app-area {text} is not six numbers"))?,
                );
            }
            _ => bail!("unknown argument {arg}"),
        }
    }
    if args.out.as_os_str().is_empty() {
        bail!("--out DIR is required");
    }
    let app_flags = [
        args.app_display.is_some(),
        args.app_trace.is_some(),
        args.injector.is_some(),
    ];
    if app_flags.contains(&true) && app_flags.contains(&false) {
        bail!("--app-display, --app-trace and --injector go together");
    }
    let through_display = app_flags.contains(&true);
    match args.client.as_deref() {
        None => {}
        Some(client) if !report::CLIENTS.contains(&client) => {
            bail!(
                "--client {client} is not one of {}",
                report::CLIENTS.join(", ")
            )
        }
        Some(client @ ("app" | "web")) if !through_display => {
            bail!("--client {client} needs --app-display, --app-trace and --injector")
        }
        Some(client @ ("phone-bridge" | "viewer")) if through_display => {
            bail!("--client {client} is this tool's own viewer; it takes no --app-display")
        }
        Some(_) => {}
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Before any thread starts: it sets an environment variable.
    #[cfg(target_os = "linux")]
    kanto_live::use_system_va_drivers();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let outcome = if std::env::args().nth(1).as_deref() == Some("launch") {
        runtime.block_on(async {
            let options = launch::Options::parse(std::env::args().skip(2))?;
            launch::run(options).await
        })
    } else {
        runtime.block_on(run())
    };
    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("The latency check could not run: {error:#}");
            ExitCode::from(2)
        }
    }
}

/// True when every budget held.
async fn run() -> Result<bool> {
    let args = args()?;
    std::fs::create_dir_all(&args.out)?;
    let daemon = LocalInstallation::default_installation()?
        .connect()
        .await
        .context("The local daemon is not running.")?;
    let (_, http) = daemon.connection().await?;
    let connection = NativeConnection::from(http);
    let fixture =
        fixture::Fixture::start(args.sync_video.as_deref(), args.loop_video.as_deref()).await?;
    let app = match (&args.app_display, &args.app_trace, &args.injector) {
        (Some(display), Some(trace), Some(injector)) => Some(app::AppLink {
            display: display.clone(),
            trace: trace.clone(),
            injector: injector.clone(),
            area: args.app_area,
        }),
        _ => None,
    };
    let viewer = viewer::Viewer::open(connection, args.profile.clone(), app.as_ref()).await?;
    let options = checks::Options {
        out: args.out.clone(),
        trace: args.trace.clone(),
        sync_video: args.sync_video.is_some(),
        sites: args.sites,
        client: args
            .client
            .clone()
            .unwrap_or_else(|| if app.is_some() { "app" } else { "viewer" }.to_owned()),
        cpu: args
            .cpu
            .iter()
            .cloned()
            .chain([cpu::Root {
                name: "tool".into(),
                pid: std::process::id(),
            }])
            .collect(),
        typing_only: args.typing_only,
        app,
    };
    let mut suite = checks::Suite::new(&viewer, &fixture, &options, args.label.clone());
    suite.run().await;
    let report = suite.report;
    std::fs::write(
        args.out.join("report.json"),
        serde_json::to_vec_pretty(&report.json())?,
    )?;
    let text = report.text();
    std::fs::write(args.out.join("report.txt"), &text)?;
    println!("{text}");
    Ok(report.failures().is_empty())
}
