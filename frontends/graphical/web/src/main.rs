use dioxus::prelude::*;
use kanto_ui::KantoBotApp;

const FAVICON: Asset = asset!("/assets/favicon.svg");

fn main() {
    #[cfg(feature = "server")]
    if let Err(error) = launch_server() {
        eprintln!("Kanto Bot server failed: {error}");
        std::process::exit(1);
    }

    #[cfg(not(feature = "server"))]
    dioxus::launch(App);
}

#[cfg(feature = "server")]
fn launch_server() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    match arguments.as_slice() {
        [command] if command.as_os_str() == "--write-package-manifest" => {
            return kanto_daemon::installation::write_package_manifest(None).map_err(Into::into);
        }
        [command, package] if command.as_os_str() == "--write-package-manifest" => {
            return kanto_daemon::installation::write_package_manifest(Some(std::path::Path::new(
                package,
            )))
            .map_err(Into::into);
        }
        [command, run] if command.as_os_str() == "--browser-runtime" => {
            return kanto_daemon::installation::print_browser_runtime(std::path::Path::new(run))
                .map_err(Into::into);
        }
        [command, data] if command.as_os_str() == "--check-install-package" => {
            return kanto_daemon::installation::check_install_package(std::path::Path::new(data))
                .map_err(Into::into);
        }
        _ => {}
    }

    // Managed startup bypasses dioxus::launch, which normally installs this.
    dioxus::logger::initialize_default();
    let mut arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    let setup_output = arguments
        .iter()
        .position(|arg| arg == "--setup-ticket")
        .map(|index| {
            arguments.remove(index);
            std::io::stdout()
        });
    let installed = std::env::current_exe()?.file_name().is_some_and(|name| {
        name.to_str() == Some(&format!("kanto-daemon{}", std::env::consts::EXE_SUFFIX))
    });
    let managed = arguments == [std::ffi::OsString::from("--managed-daemon")]
        || (arguments.is_empty() && installed);
    if managed {
        return match setup_output {
            Some(output) => kanto_daemon::installation::show_running_setup_ticket(output),
            None => kanto_daemon::installation::launch(App),
        }
        .map_err(Into::into);
    }
    if !arguments.is_empty() && arguments != [std::ffi::OsString::from("--standalone")] {
        return Err(
            "Usage: kanto-daemon [--managed-daemon | --standalone] [--setup-ticket]".into(),
        );
    }
    kanto_daemon::launch_ssr(App, setup_output).map_err(Into::into)
}

#[component]
fn App() -> Element {
    // Server rendering receives the daemon's authenticated in-process client.
    // Browser hydration keeps its own same-origin transport.
    #[cfg(feature = "server")]
    {
        let connection = use_hook(kanto_daemon::presentation::in_process_connection);
        kanto_ui::provide_in_process_client(connection);
    }
    rsx! {
        document::Title { "Kanto Bot" }
        document::Link { rel: "icon", r#type: "image/svg+xml", href: FAVICON }
        KantoBotApp {}
    }
}
