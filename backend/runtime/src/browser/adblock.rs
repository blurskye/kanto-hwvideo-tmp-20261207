//! Ad blocking settings for one owner: read them, change them and hand them to the
//! owner's running browsers. AgentFox's engine does the blocking; Kanto keeps the choice.
use super::{
    service::{check_settings_caller, checked_profile, storage_failed},
    sessions::{Actor, Person},
};
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    projects::effect::LiveAuthority,
    resources::RuntimeHandles,
    storage::db::{queries::browser as queries, Database},
};
use kanto_contracts::browser::*;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The engine refuses larger lists.
const MAX_LIST: u64 = 8 * 1024 * 1024;
const LIST_CHECK: Duration = Duration::from_secs(20);

/// The helper's ad blocking arguments, for a browser start or a live change.
pub(crate) fn helper_settings(settings: &BrowserAdblock) -> Map<String, Value> {
    let lists: Vec<Value> = settings
        .lists
        .iter()
        .filter(|list| list.on)
        .map(|list| {
            json!({
                "name": list.name,
                "url": list.url,
                "tracker": built_in_list(&list.id).is_some_and(|built_in| built_in.tracker),
            })
        })
        .collect();
    let on = settings.on_level().engine_level();
    let sites: Map<String, Value> = settings
        .sites
        .iter()
        .map(|(site, blocks)| (site.clone(), json!(if *blocks { on } else { "off" })))
        .collect();
    let mut arguments = Map::new();
    arguments.insert("adblock".into(), json!(settings.level.engine_level()));
    arguments.insert("adblock_lists".into(), json!(lists));
    arguments.insert("adblock_rules".into(), json!(settings.engine_rules()));
    arguments.insert("adblock_sites".into(), Value::Object(sites));
    arguments
}

pub async fn browser_adblock(
    database: &Database,
    principal: &Principal,
    authority: LiveAuthority,
) -> BrowserResult<BrowserAdblock> {
    check_settings_caller(principal, &authority).await?;
    queries::adblock(database, principal.user_id())
        .await
        .map_err(|_| storage_failed())
}

/// Saves one change and applies it to the owner's running browsers. A list being
/// added is downloaded first, so an address that isn't a list is refused.
pub async fn change_browser_adblock(
    caller: AuthenticatedCaller,
    request: ChangeBrowserAdblock,
) -> BrowserResult<BrowserAdblockSaved> {
    if !caller.principal().is_admin() {
        return Err(BrowserError::Unauthorized);
    }
    if let BrowserAdblockChange::AddList { url } = &request.change {
        let list = filter_list(url).ok_or(BrowserError::InvalidRequest)?;
        check_list(&list.url).await?;
    }
    let resources = caller.resources();
    let database = &resources.store.database;
    let owner = caller.principal().user_id();
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| storage_failed())?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| BrowserError::Unauthorized)?;
    if !queries::enabled_owner(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?
    {
        return Err(BrowserError::Unauthorized);
    }
    let mut settings = queries::adblock_in(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?;
    settings.apply(&request.change)?;
    settings.revision = queries::save_adblock_in(&mut tx, owner, &settings)
        .await
        .map_err(|_| storage_failed())?;
    tx.commit().await.map_err(|_| storage_failed())?;
    let rules_rejected = resources
        .handles
        .browsers
        .apply_adblock(owner, helper_settings(&settings))
        .await;
    Ok(BrowserAdblockSaved {
        settings,
        rules_rejected,
    })
}

/// Downloads the start of a list, as the engine will, and checks that it is one.
async fn check_list(url: &str) -> BrowserResult<()> {
    let unreachable = || BrowserError::Failed {
        detail: "Couldn't download that list.".into(),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LIST_CHECK)
        .user_agent("AgentFox/filter-lists")
        .build()
        .map_err(|_| unreachable())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| unreachable())?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_LIST)
    {
        return Err(BrowserError::Failed {
            detail: "That list is too big.".into(),
        });
    }
    let mut start = Vec::new();
    while start.len() < 64 * 1024 && start.iter().filter(|byte| **byte == b'\n').count() < 16 {
        match response.chunk().await.map_err(|_| unreachable())? {
            Some(chunk) => start.extend_from_slice(&chunk),
            None => break,
        }
    }
    if looks_like_list(&start) {
        Ok(())
    } else {
        Err(BrowserError::Failed {
            detail: "That address isn't a filter list.".into(),
        })
    }
}

/// The engine's own check: a header or comment within the first 16 lines.
fn looks_like_list(start: &[u8]) -> bool {
    String::from_utf8_lossy(start)
        .lines()
        .take(16)
        .any(|line| line.starts_with('!') || line.starts_with("[Adblock"))
}

/// What the engine blocked on the page a person's tab shows. Reading it never takes
/// the person's input.
pub async fn page_shields(
    handles: &RuntimeHandles,
    owner: &str,
    client: &str,
    authority: LiveAuthority,
    request: BrowserPageShieldsRequest,
) -> BrowserResult<BrowserPageShields> {
    let profile = checked_profile(&request.profile)?;
    if request.tab == 0 || handles.browsers.view(owner, profile)?.session != request.session {
        return Err(BrowserError::InvalidRequest);
    }
    let actor = Actor::Person(Person::new(client.to_owned(), authority));
    let outcome = handles
        .browsers
        .command(
            owner,
            profile,
            actor,
            BrowserCommand::Adblock {
                tab: Some(request.tab),
                level: None,
                scope: BrowserAdblockScope::Tab,
            },
            Vec::new(),
        )
        .await?;
    outcome.shields.ok_or_else(|| BrowserError::Failed {
        detail: "The browser didn't say what it blocked.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_gets_the_lists_on_the_rules_and_each_site_level() {
        let mut settings = BrowserAdblock::default();
        settings
            .apply(&BrowserAdblockChange::Rules {
                rules: "! note\n||ads.example^\n".into(),
            })
            .unwrap();
        settings
            .apply(&BrowserAdblockChange::Site {
                site: "example.com".into(),
                on: false,
            })
            .unwrap();
        settings
            .apply(&BrowserAdblockChange::Level {
                level: BrowserBlocking::Strict,
            })
            .unwrap();
        settings
            .apply(&BrowserAdblockChange::Site {
                site: "other.org".into(),
                on: false,
            })
            .unwrap();
        let arguments = helper_settings(&settings);
        assert_eq!(arguments["adblock"], "aggressive");
        let lists = arguments["adblock_lists"].as_array().unwrap();
        assert_eq!(lists.len(), 3);
        assert_eq!(lists[1]["tracker"], true);
        assert_eq!(arguments["adblock_rules"], json!(["||ads.example^"]));
        assert_eq!(
            arguments["adblock_sites"],
            json!({"example.com": "off", "other.org": "off"})
        );
        settings
            .apply(&BrowserAdblockChange::Level {
                level: BrowserBlocking::Off,
            })
            .unwrap();
        settings
            .apply(&BrowserAdblockChange::Site {
                site: "news.example".into(),
                on: true,
            })
            .unwrap();
        assert_eq!(
            helper_settings(&settings)["adblock_sites"]["news.example"],
            "standard"
        );
    }

    #[test]
    fn a_list_starts_with_a_header_or_comment() {
        assert!(looks_like_list(b"[Adblock Plus 2.0]\n||ads.example^\n"));
        assert!(looks_like_list(b"! Title: Pro\n"));
        assert!(!looks_like_list(b"<!doctype html><html>"));
    }
}
