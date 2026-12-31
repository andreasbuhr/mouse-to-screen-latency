//! Build tool. Needs nothing but cargo, on every operating system.
//!
//! `cargo xtask build` writes the finished website to `dist/`.
//! `cargo xtask serve` does the same and serves it on http://localhost:8080.

use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent directory")?
        .to_path_buf();
    match std::env::args().nth(1).as_deref() {
        Some("build") => build(&root),
        Some("serve") => {
            build(&root)?;
            serve(&root.join("dist"))
        }
        _ => {
            eprintln!("usage: cargo xtask build | serve");
            std::process::exit(2);
        }
    }
}

/// The version that the page shows: v0.<number of commits>, with a plus sign if
/// there are changes that are not committed.
fn version(root: &Path) -> Result<String> {
    let git = |args: &[&str]| -> Result<String> {
        let output = Command::new("git").current_dir(root).args(args).output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into());
        }
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    if git(&["rev-parse", "--is-shallow-repository"])? == "true" {
        return Err(
            "the version number needs the whole history: fetch without a depth limit".into(),
        );
    }
    let changed = !git(&["status", "--porcelain"])?.is_empty();
    Ok(format!(
        "v0.{}{}",
        git(&["rev-list", "--count", "HEAD"])?,
        if changed { "+" } else { "" }
    ))
}

fn build(root: &Path) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(["build", "--release", "--package", "app"])
        .args(["--target", "wasm32-unknown-unknown"])
        .env("SITE_VERSION", version(root)?)
        .status()?;
    if !status.success() {
        return Err("building the wasm module failed".into());
    }

    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let dist = root.join("dist");
    if dist.exists() {
        fs::remove_dir_all(&dist)?;
    }
    fs::create_dir_all(&dist)?;

    let mut output = wasm_bindgen_cli_support::Bindgen::new()
        .input_path(target.join("wasm32-unknown-unknown/release/app.wasm"))
        .web(true)?
        .typescript(false)
        .generate_output()?;

    // The wasm module goes into a script file as base64. The page then never
    // calls fetch(), and its content security policy can forbid every
    // connection with `connect-src 'none'`.
    let wasm = output.wasm_mut().emit_wasm();
    fs::write(dist.join("app.js"), output.js())?;
    fs::write(
        dist.join("app_wasm.js"),
        format!("export default \"{}\";\n", base64(&wasm)),
    )?;
    for entry in fs::read_dir(root.join("web"))? {
        let entry = entry?;
        fs::copy(entry.path(), dist.join(entry.file_name()))?;
    }
    // Tells GitHub Pages to serve the files as they are.
    fs::write(dist.join(".nojekyll"), "")?;
    println!("dist/ is ready, wasm module: {} KiB", wasm.len() / 1024);
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(ALPHABET[(word >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// A minimal file server. Browsers give a page access to the camera only over
/// https or on localhost, so opening the file directly does not work.
fn serve(dist: &Path) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:8080")?;
    println!("open http://localhost:8080, stop with Ctrl-C");
    for stream in listener.incoming() {
        // A browser that closes a connection early is no reason to stop.
        if let Err(error) = stream.map_err(Into::into).and_then(|s| answer(s, dist)) {
            eprintln!("{error}");
        }
    }
    Ok(())
}

fn answer(mut stream: TcpStream, dist: &Path) -> Result<()> {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request)?;
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    let name = if path == "/" {
        "index.html"
    } else {
        &path[1..]
    };
    // dist/ has no subdirectories, so a name with a slash is never valid.
    let body = if name.contains(['/', '\\']) || name.contains("..") {
        None
    } else {
        fs::read(dist.join(name)).ok()
    };
    let kind = match Path::new(name).extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        _ => "application/octet-stream",
    };
    let (status, body) = match body {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", b"not found".to_vec()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)?;
    Ok(())
}
