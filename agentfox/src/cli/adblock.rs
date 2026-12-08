use super::*;

pub(crate) const HELP: &str = "agentfox adblock status|set|lists|update|rules|blocked\n\
  set [off|standard|aggressive|inherit] [--scope session|site|context|account]\n\
      [--site HOST] [--cosmetic on|off] [--scriptlets on|off] [--annoyances on|off]\n\
  rules [list|add RULE...|clear]\n\
  blocked [--cursor N] [--limit N]\n\
  Tab operations accept --context ID (default: selected tab).\n";

pub(super) fn command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let payload = payload(args)?;
    execute_and_format(client, options, "network", &payload, Some("get"))
}

fn payload(args: &[String]) -> Result<Value, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let mut root = json!({"action":"adblock", "shield":{"op":action}});
    let mut rest = args
        .get(1..)
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .peekable();
    match action {
        "status" | "lists" | "update" | "blocked" => {}
        "set" => {
            if rest.peek().is_some_and(|value| !value.starts_with('-')) {
                root["shield"]["level"] = json!(rest.next());
            }
        }
        "rules" => match rest.next() {
            Some("add") => {
                root["shield"]["op"] = json!("add-rules");
                root["shield"]["rules"] = json!(rest.collect::<Vec<_>>());
                return checked(root);
            }
            Some("clear") => root["shield"]["op"] = json!("clear-rules"),
            None | Some("list") => {}
            Some(_) => {
                return Err(bad_request(
                    "adblock rules expects list, add RULE..., or clear",
                ))
            }
        },
        _ => return Err(bad_request(HELP)),
    }
    while let Some(flag) = rest.next() {
        let value = rest
            .next()
            .ok_or_else(|| bad_request(format!("{flag} needs a value")))?;
        let (parent, key, value) = match (action, flag) {
            ("set" | "status" | "blocked", "--context") => (&mut root, "context", json!(value)),
            ("set", "--scope") => (&mut root["shield"], "scope", json!(value)),
            ("set", "--site") => (&mut root["shield"], "site", json!(value)),
            ("set", "--cosmetic" | "--scriptlets" | "--annoyances") => (
                &mut root["shield"],
                &flag[2..],
                json!(match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad_request(format!("{flag} expects on or off"))),
                }),
            ),
            ("blocked", "--cursor" | "--limit") => (
                &mut root["shield"],
                &flag[2..],
                json!(value
                    .parse::<u64>()
                    .map_err(|_| bad_request(format!("{flag} requires a nonnegative integer")))?),
            ),
            _ => return Err(bad_request(format!("unexpected adblock argument {flag:?}"))),
        };
        if parent.get(key).is_some() {
            return Err(bad_request(format!("duplicate {flag}")));
        }
        parent[key] = value;
    }
    checked(root)
}

fn checked(payload: Value) -> Result<Value, DaemonError> {
    crate::capabilities::validate_native_payload("network", &payload).map_err(bad_request)?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_routes_to_the_existing_network_family() {
        let args = ["set", "standard", "--scope", "context", "--context", "tab"];
        let args = args.map(str::to_string);
        assert_eq!(
            payload(&args).unwrap(),
            json!({"action":"adblock","context":"tab","shield":{"op":"set","scope":"context","level":"standard"}})
        );
        let bounds = ["blocked", "--limit", "129"].map(str::to_string);
        assert!(payload(&bounds).is_err());
    }
}
