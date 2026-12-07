//! `kanto-browser-input DISPLAY_DIR`: the live input devices of one browser display,
//! for checks that run the packaged browser without the daemon. Reads JSON lines on
//! stdin and answers each once it is written to the compositor:
//!
//! - `{"area": {"x", "y", "width", "height", "windowWidth", "windowHeight"}}`: where the
//!   page sits in the window, in device pixels;
//! - `{"event": {"kind": ...}}`: one viewer event, as the live data channel carries it;
//! - `{"release": true}`: let go of everything held.
//!
//! Each answer is `{"ok": true, "inject_us": N}`, the microseconds the line took.

use kanto_browser_input::{Area, Injector};
use kanto_contracts::browser::BrowserInputEvent;
use serde::Deserialize;
use std::io::{BufRead as _, Write as _};
use std::process::ExitCode;
use std::time::Instant;

const VIEWER: &str = "probe";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    window_width: u32,
    window_height: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(default)]
    area: Option<Place>,
    #[serde(default)]
    event: Option<BrowserInputEvent>,
    #[serde(default)]
    release: bool,
}

fn main() -> ExitCode {
    let Some(display_dir) = std::env::args_os().nth(1) else {
        eprintln!("usage: kanto-browser-input DISPLAY_DIR");
        return ExitCode::from(2);
    };
    let injector = match Injector::start(display_dir.into()) {
        Ok(injector) => injector,
        Err(error) => {
            eprintln!("kanto-browser-input: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let started = Instant::now();
        let answer = match serde_json::from_str::<Line>(&line) {
            Ok(line) => {
                if let Some(place) = line.area {
                    injector.set_area(Area {
                        x: place.x,
                        y: place.y,
                        width: place.width,
                        height: place.height,
                        window_width: place.window_width,
                        window_height: place.window_height,
                    });
                }
                if let Some(event) = line.event.filter(|event| event.validate().is_ok()) {
                    injector.send(VIEWER, event, None);
                }
                if line.release {
                    injector.release(VIEWER);
                }
                injector.sync();
                serde_json::json!({"ok": true, "inject_us": started.elapsed().as_micros() as u64})
            }
            Err(error) => serde_json::json!({"ok": false, "error": error.to_string()}),
        };
        if writeln!(out, "{answer}")
            .and_then(|()| out.flush())
            .is_err()
        {
            break;
        }
    }
    ExitCode::SUCCESS
}
