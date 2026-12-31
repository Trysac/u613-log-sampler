//! Executable wrapper over `log_sampler::cli::run`.

use std::io::{self, Write};

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut errors = io::stderr().lock();
    let code = log_sampler::cli::run(&args, &mut input, &mut output, &mut errors);
    let code = if output.flush().is_err() && code == 0 {
        1
    } else {
        code
    };
    std::process::exit(code);
}
