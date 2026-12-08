use std::net::IpAddr;
use std::time::Duration;

use serde_json::{json, Value};
use url::{Host, Url};

use crate::bidi::BidiConnection;

const EXIT_URL: &str = "https://api64.ipify.org/";
const ICE_PROBE: &str = r#"(async () => {
    if (typeof RTCPeerConnection !== 'function') return 'disabled';
    const pc = new RTCPeerConnection({iceServers: []});
    try {
        const result = new Promise(resolve => {
            const timer = setTimeout(() => resolve('inconclusive'), 3000);
            pc.onicecandidate = ({candidate}) => {
                if (!candidate || candidate.candidate) {
                    clearTimeout(timer);
                    resolve(candidate ? 'candidate_observed' : 'none_observed');
                }
            };
        });
        pc.createDataChannel('agentfox-network-check');
        await pc.setLocalDescription(await pc.createOffer());
        return await result;
    } finally { pc.close(); }
})()"#;

async fn evaluate(
    browser: &BidiConnection,
    context: &str,
    expression: &str,
) -> Result<Value, String> {
    browser
        .call(
            "script.evaluate",
            json!({
                "target":{"context":context,"sandbox":"agentfox-network-check"},
                "expression":expression, "awaitPromise":true, "resultOwnership":"none",
            }),
        )
        .await
        .map(|response| response["result"]["value"].clone())
}

pub(crate) async fn run_check(browser: &BidiConnection) -> Result<Value, String> {
    let url = std::env::var("AGENTFOX_NET_CHECK_URL").unwrap_or_else(|_| EXIT_URL.into());
    let parsed = Url::parse(&url).map_err(|_| "invalid network check URL")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("network check URL must be HTTP(S) without credentials".into());
    }
    let created = browser
        .call(
            "browsingContext.create",
            json!({"type":"tab", "background":true}),
        )
        .await?;
    let context = created["context"]
        .as_str()
        .ok_or("network check could not create a tab")?;

    let ice = tokio::time::timeout(
        Duration::from_secs(4),
        evaluate(browser, context, ICE_PROBE),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .and_then(|value| value.as_str().map(str::to_string))
    .unwrap_or_else(|| "inconclusive".into());
    let exit_ip = tokio::time::timeout(Duration::from_secs(8), async {
        browser
            .call(
                "browsingContext.navigate",
                json!({"context":context, "url":url,"wait":"complete"}),
            )
            .await
            .ok()?;
        let body = evaluate(
            browser,
            context,
            "document.body?.textContent?.slice(0, 128) || ''",
        )
        .await
        .ok()?;
        body.as_str()?.trim().parse::<IpAddr>().ok()
    })
    .await
    .ok()
    .flatten();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        browser.call("browsingContext.close", json!({"context":context})),
    )
    .await;
    let dns = match (parsed.host(), exit_ip.is_some()) {
        (Some(Host::Domain(_)), true) => "hostname_reached_resolver_not_attributed",
        (Some(Host::Domain(_)), false) => "inconclusive",
        _ => "not_exercised_ip_literal",
    };
    let status = match (ice.as_str(), exit_ip.is_some()) {
        ("candidate_observed", _) => "ice_candidate_observed",
        ("disabled" | "none_observed", true) => "probe_passed",
        _ => "inconclusive",
    };
    Ok(json!({"status":status, "exit_ip":exit_ip, "dns":dns, "webrtc":ice}))
}
