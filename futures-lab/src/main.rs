use std::process::ExitCode;

fn main() -> ExitCode {
    match futures_lab::run_cli(std::env::args_os().skip(1)) {
        Ok(report) => {
            if serde_json::to_writer(std::io::stdout().lock(), &report).is_err() {
                eprintln!("Не удалось записать отчёт");
                return ExitCode::FAILURE;
            }
            println!();
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
