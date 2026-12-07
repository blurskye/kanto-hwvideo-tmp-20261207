#![recursion_limit = "256"]

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match kanto_cli::app::run_with_stdio(std::env::args().skip(1)).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if let Some(parse) = error.downcast_ref::<clap::Error>() {
                let _ = parse.print();
                return if parse.exit_code() == 0 {
                    std::process::ExitCode::SUCCESS
                } else {
                    std::process::ExitCode::FAILURE
                };
            }
            eprintln!("{}", kanto_cli::app::failure_message(&error));
            std::process::ExitCode::FAILURE
        }
    }
}
