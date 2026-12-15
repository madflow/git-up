use std::io::{self, Write};
use std::time::Duration;

use pep440_rs::Version;

use crate::git::Git;
use crate::{paint, update::enabled};

pub(crate) fn show(git: &Git) {
    let version = env!("CARGO_PKG_VERSION");
    println!(
        "GitUp version is: {}",
        paint(&format!("v{version}"), "32", false)
    );
    if !enabled(git, "updates.check", true) {
        return;
    }
    print!("Checking for updates...");
    let _ = io::stdout().flush();
    let local = version.parse::<Version>();
    match (local, latest()) {
        (Ok(local), Some((remote, display))) if remote > local => {
            println!(
                "\rRecent version is: {}",
                paint(&format!("v{display}"), "1;33", false)
            );
            println!("Install a newer build of git-up to get the update.");
        }
        _ => println!("\r{:80}", ""),
    }
}

fn latest() -> Option<(Version, String)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let response: serde_json::Value = agent
        .get("https://pypi.org/pypi/git-up/json")
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    let text = response.get("info")?.get("version")?.as_str()?;
    Some((text.parse().ok()?, text.into()))
}
