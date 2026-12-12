use std::process::ExitCode;

fn main() -> ExitCode {
    match maerg::run() {
        Ok(output) => {
            if let Err(error) = output.print() {
                blad::diagnostic!("error: cannot render command output: {error}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let exit_code = error.exit_code();
            if let Err(report_error) = error.print() {
                blad::diagnostic!("error: failed to report command failure: {report_error}");
                return ExitCode::FAILURE;
            }

            ExitCode::from(exit_code)
        }
    }
}
