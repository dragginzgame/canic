//! One read-only collector at a time, independent of browser request frequency.

#[cfg(test)]
mod tests;

use super::{declared_routes, escape, render};
use crate::view::{MAX_REPORT_BYTES, Viewer};
use canic_host::{Error, Fleet, Result};
use std::{future::Future, path::Path, time::Duration};

const INTERVAL: Duration = Duration::from_secs(30);

pub(crate) async fn collect(
    config_path: &Path,
    root: &Path,
    managers: &[String],
    identity: Option<&canic_host::InspectionSession>,
    wallet: Option<&str>,
    configuration: Option<&canic_host::SelectedFleet>,
) -> Result<Fleet> {
    let wallet = if let Some(principal) = wallet {
        Some(canic_host::wallet(principal).await?)
    } else {
        None
    };
    let mut snapshot =
        canic_host::fleet_with_identity(root, managers, configuration, identity).await?;
    if let Some(config) = configuration
        && snapshot
            .canisters
            .iter()
            .any(|c| c.module_hash.is_some() && c.wasm_bytes.is_none())
    {
        let base = config_path.parent().unwrap_or(Path::new("."));
        let paths: std::collections::BTreeSet<_> = config
            .config
            .canisters
            .values()
            .filter_map(|slot| slot.wasm.as_ref())
            .collect();
        let sizes: std::collections::BTreeMap<_, _> = paths
            .into_iter()
            .filter_map(|path| canic_host::inspect(&base.join(path)).ok())
            .map(|artifact| (artifact.sha256, artifact.bytes))
            .collect();
        for canister in &mut snapshot.canisters {
            if canister.wasm_bytes.is_none()
                && let Some(hash) = &canister.module_hash
            {
                canister.wasm_bytes = sizes.get(hash).copied();
            }
        }
    }
    snapshot.wallet = wallet;
    Ok(snapshot)
}

fn report(snapshot: &Fleet, links: &[crate::args::RouteLink]) -> Result<String> {
    let html = render(snapshot, &declared_routes(snapshot, links)?);
    // Leave bounded space for the live status and an escaped diagnostic.
    if html.len() > MAX_REPORT_BYTES - 8192 {
        return Err(Error::Invalid(
            "live fleet report exceeds its byte budget".into(),
        ));
    }
    Ok(html)
}

struct Page {
    last: String,
    current: String,
    revision: u64,
}

impl Page {
    fn new(html: String) -> Self {
        let mut page = Self {
            last: html,
            current: String::new(),
            revision: 0,
        };
        page.decorate(None);
        page
    }

    fn update(&mut self, result: Result<String>) {
        match result {
            Ok(html) => {
                self.last = html;
                self.decorate(None);
            }
            Err(error) => self.decorate(Some(
                &error.to_string().chars().take(500).collect::<String>(),
            )),
        }
    }

    fn decorate(&mut self, error: Option<&str>) {
        self.revision = self.revision.saturating_add(1);
        let seconds = INTERVAL.as_secs();
        let class = if error.is_some() { "warning" } else { "scope" };
        let notice = error.map_or_else(
            || "Automatic read-only observations are active.".into(),
            |error| {
                format!(
                    "<strong>Refresh failed — showing the last completed snapshot.</strong> {}",
                    escape(error)
                )
            },
        );
        let status = format!(
            "<aside id=watch-status class={class} data-revision=\"{}\"><strong>Live fleet</strong><p>{notice}</p><p>Checks start {seconds} seconds after each completed check. The page reloads every {seconds} seconds. Partial observations remain marked unknown. Ctrl-C in the viewer terminal stops monitoring.</p></aside>",
            self.revision
        );
        self.current = self
            .last
            .replacen("<main>", &format!("<main>{status}"), 1)
            .replacen(
                "</head>",
                &format!("<meta http-equiv=refresh content={seconds}></head>"),
                1,
            )
            .replacen(
                "Regenerate the report to refresh.",
                "Automatic observation; timestamps show when each result was sampled.",
                1,
            );
    }
}

async fn refresh_while_serving<F>(viewer: &Viewer, html: &str, refresh: F) -> Result<Result<String>>
where
    F: Future<Output = Result<String>>,
{
    tokio::pin!(refresh);
    loop {
        tokio::select! {
            result = &mut refresh => return Ok(result),
            () = tokio::time::sleep(Duration::from_millis(100)) => viewer.poll(html.as_bytes())?,
        }
    }
}

pub(crate) async fn watch<F: Future<Output = Result<Fleet>>>(
    collect: impl Fn() -> F,
    links: &[crate::args::RouteLink],
    initial: &Fleet,
    port: u16,
    open: bool,
) -> Result<()> {
    let mut page = Page::new(report(initial, links)?);
    let viewer = Viewer::new(port, open, "Automatic read-only checks")?;
    loop {
        // Waiting is part of this single future: no overlapping scans or catch-up bursts.
        let next = async {
            tokio::time::sleep(INTERVAL).await;
            report(&collect().await?, links)
        };
        let result = refresh_while_serving(&viewer, &page.current, next).await?;
        if let Err(error) = &result {
            eprintln!("Fleet refresh failed; last completed snapshot retained: {error}");
        }
        page.update(result);
    }
}
