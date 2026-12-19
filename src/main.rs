use compact_plan::{plan, read_manifest, Config, Format};
use std::env;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::process::ExitCode;

const HELP: &str = "\
compact-plan INPUT [--delta] [--config FILE] [--html] [--out FILE]

INPUT          File manifest in UTF-8 JSON Lines, or - for stdin
--delta        Read exported active Delta add actions
--html         Render an offline report instead of JSON
--config FILE  JSON with target_bytes, max_input_bytes and optional max_rewrite_bytes
--out FILE     Write a new file instead of stdout. Existing files are never replaced.
-h, --help     Print this help
-V, --version  Print version";

fn config(path: &str) -> Result<Config, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(65537).read_to_end(&mut bytes))
        .map_err(|e| format!("{path}: {e}"))?;
    if bytes.len() > 65536 {
        return Err("configuration exceeds 64 KiB".into());
    }
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(json).map_err(|e| format!("{path}: {e}"))
}

fn run() -> Result<(), String> {
    let mut args = env::args_os()
        .skip(1)
        .map(|a| a.into_string().map_err(|_| "arguments must be UTF-8"));
    let mut delta = false;
    let mut html = false;
    let mut input = None;
    let mut output = None;
    let mut settings = None;
    while let Some(arg) = args.next() {
        let arg = arg?;
        match arg.as_str() {
            "--help" | "-h" => return writeln!(io::stdout(), "{HELP}").map_err(|e| e.to_string()),
            "--version" | "-V" => {
                return writeln!(io::stdout(), "compact-plan {}", env!("CARGO_PKG_VERSION"))
                    .map_err(|e| e.to_string());
            }
            "--delta" if !delta => delta = true,
            "--html" if !html => html = true,
            "--config" | "--out" => {
                let dest = if arg == "--config" {
                    &mut settings
                } else {
                    &mut output
                };
                if dest.is_some() {
                    return Err(format!("duplicate option: {arg}"));
                }
                let path = args
                    .next()
                    .transpose()?
                    .filter(|x| !x.starts_with('-') && !x.is_empty())
                    .ok_or_else(|| format!("{arg} requires a file name"))?;
                *dest = Some(path);
            }
            "-" if input.is_none() => input = Some(arg),
            _ if !arg.starts_with('-') && input.is_none() => input = Some(arg),
            _ => return Err(format!("unknown or repeated argument: {arg}")),
        }
    }
    let input = input.ok_or(HELP)?;
    let cfg = settings
        .as_deref()
        .map(config)
        .transpose()?
        .unwrap_or_default();
    let format = if delta {
        Format::DeltaAdds
    } else {
        Format::Manifest
    };
    let files = if input == "-" {
        read_manifest(io::stdin().lock(), format)
    } else {
        let file = File::open(&input).map_err(|e| format!("{input}: {e}"))?;
        read_manifest(BufReader::new(file), format)
    }
    .map_err(|e| format!("{input}: {e}"))?;
    let result = plan(files, cfg)?;
    let mut data = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?;
    if html {
        // Keep untrusted file names inside the inert JSON script element.
        data = include_str!("report.html").replace("__PLAN_DATA__", &data.replace('<', "\\u003c"));
    } else {
        data.push('\n');
    }
    if let Some(path) = output {
        File::create_new(&path)
            .and_then(|mut file| file.write_all(data.as_bytes()))
            .map_err(|e| format!("{path}: {e}"))
    } else {
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(data.as_bytes())
            .and_then(|()| stdout.flush())
            .map_err(|e| e.to_string())
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("compact-plan: {message}");
            ExitCode::FAILURE
        }
    }
}
