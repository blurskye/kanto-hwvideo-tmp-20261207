use super::*;

pub(super) const fn meta(
    defaults: &'static str,
    bounds: &'static str,
    classification: &'static str,
    example: &'static str,
) -> CommandMeta {
    CommandMeta {
        defaults,
        bounds,
        classification,
        example,
    }
}
pub(super) const fn command(
    name: &'static str,
    route: NativeRoute,
    fields: &'static [FieldSpec],
    contracts: &'static [ActionContract],
    meta: CommandMeta,
) -> NativeCommandSpec {
    command_with_rules(name, route, fields, contracts, &[], meta)
}

pub(super) const fn command_with_rules(
    name: &'static str,
    route: NativeRoute,
    fields: &'static [FieldSpec],
    contracts: &'static [ActionContract],
    rules: &'static [PayloadRule],
    meta: CommandMeta,
) -> NativeCommandSpec {
    NativeCommandSpec {
        name,
        route,
        fields,
        contracts,
        rules,
        defaults: meta.defaults,
        bounds: meta.bounds,
        classification: meta.classification,
        example: meta.example,
    }
}

pub(super) const STORAGE_RULES: &[PayloadRule] = &[
    schema_rule(&[condition("area", "local")], LOCAL_STORAGE_STRING_SCHEMAS),
    schema_rule(
        &[condition("area", "session")],
        LOCAL_STORAGE_STRING_SCHEMAS,
    ),
    rule(
        &[condition("area", "local"), condition("action", "get")],
        &["key"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "local"), condition("action", "set")],
        &["key", "value"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "session"), condition("action", "get")],
        &["key"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "session"), condition("action", "set")],
        &["key", "value"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("area", "indexeddb"),
            condition("action", "delete-db"),
        ],
        &["database"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "indexeddb"), condition("action", "clear")],
        &["database", "store"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("area", "indexeddb"),
            condition("action", "delete"),
        ],
        &["database", "store", "key"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "indexeddb"), condition("action", "put")],
        &["database", "store", "record"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "cache"), condition("action", "clear")],
        &["name"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("area", "cache"),
            condition("action", "delete-cache"),
        ],
        &["name"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("area", "cache"),
            condition("action", "delete-entry"),
        ],
        &["name", "url"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "cache"), condition("action", "put")],
        &["name", "url", "body"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "opfs"), condition("action", "read")],
        &["path"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "opfs"), condition("action", "write")],
        &["path", "content"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "opfs"), condition("action", "mkdir")],
        &["path"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "opfs"), condition("action", "delete")],
        &["path"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "opfs"), condition("action", "move")],
        &["from", "to"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("area", "workers"),
            condition("action", "unregister"),
        ],
        &["scope"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[condition("area", "workers"), condition("action", "update")],
        &["scope"],
        FieldCardinality::None,
        &[],
    ),
];

pub(super) const STORAGE_ACTIONS: &[(&str, &[&str])] = &[
    ("local", &["list", "get", "set", "clear"]),
    ("session", &["list", "get", "set", "clear"]),
    ("all", &["list", "inspect", "persist"]),
    (
        "indexeddb",
        &["list", "inspect", "delete-db", "clear", "delete", "put"],
    ),
    (
        "cache",
        &[
            "list",
            "inspect",
            "clear",
            "delete-cache",
            "delete-entry",
            "put",
        ],
    ),
    (
        "opfs",
        &[
            "list", "inspect", "read", "write", "mkdir", "delete", "move",
        ],
    ),
    ("workers", &["list", "inspect", "unregister", "update"]),
];

pub(super) const LOCAL_STORAGE_STRING_SCHEMAS: &[FieldSchemaConstraint] = &[
    FieldSchemaConstraint {
        field: "key",
        schema: &STRING_NODE,
    },
    FieldSchemaConstraint {
        field: "value",
        schema: &STRING_NODE,
    },
];

pub(super) const NETWORK_RULES: &[PayloadRule] = &[
    rule(
        &[condition("action", "adblock")],
        &[],
        FieldCardinality::None,
        &["request", "intercept", "path", "url"],
    ),
    default_rule(
        &[condition("action", "start")],
        &[FieldDefaultConstraint {
            field: "capture_bodies",
            value: DefaultValue::Boolean(true),
        }],
    ),
    default_rule(
        &[condition("action", "get")],
        &[FieldDefaultConstraint {
            field: "include_bodies",
            value: DefaultValue::Boolean(true),
        }],
    ),
    rule(
        &[
            condition("action", "auth"),
            condition("auth_action", "provideCredentials"),
        ],
        &["username", "password"],
        FieldCardinality::None,
        &[],
    ),
    at_least_one_rule(
        &[condition("action", "websocket-send")],
        &["socket", "serial"],
    ),
    exactly_one_rule(
        &[condition("action", "websocket-send")],
        &["text", "base64"],
    ),
    at_least_one_rule(
        &[condition("action", "websocket-inject")],
        &["socket", "serial"],
    ),
    exactly_one_rule(
        &[condition("action", "websocket-inject")],
        &["text", "base64"],
    ),
    at_least_one_rule(
        &[condition("action", "eventsource-inject")],
        &["source", "channel"],
    ),
    at_most_one_rule(
        &[condition("action", "http-send")],
        &["body", "base64", "json"],
    ),
    schema_rule(
        &[condition("action", "http-send")],
        &[FieldSchemaConstraint {
            field: "body",
            schema: &STRING_NODE,
        }],
    ),
];

pub(super) const WAIT_RULES: &[PayloadRule] = &[at_least_one_rule(
    &[],
    &["ms", "url", "load", "fn", "text", "selector"],
)];

pub(super) const INSERT_POSITIONS_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &["beforebegin", "afterbegin", "beforeend", "afterend"],
    bounds: NO_BOUNDS,
};
pub(super) const MOVE_POSITIONS_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &["append", "prepend", "before", "after"],
    bounds: NO_BOUNDS,
};
pub(super) const CLONE_POSITIONS_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &["append", "prepend"],
    bounds: NO_BOUNDS,
};
pub(super) const DOM_RULES: &[PayloadRule] = &[
    forbid_rule(&[condition("action", "remove")], &["position"]),
    default_rule(
        &[condition("action", "insert")],
        &[FieldDefaultConstraint {
            field: "position",
            value: DefaultValue::String("beforeend"),
        }],
    ),
    default_rule(
        &[condition("action", "move")],
        &[FieldDefaultConstraint {
            field: "position",
            value: DefaultValue::String("append"),
        }],
    ),
    default_rule(
        &[condition("action", "clone")],
        &[FieldDefaultConstraint {
            field: "position",
            value: DefaultValue::String("append"),
        }],
    ),
    rule(
        &[condition("action", "set-property")],
        &["name", "value"],
        FieldCardinality::None,
        &[],
    ),
    at_least_one_rule(&[condition("action", "replace")], &["source", "html"]),
    schema_rule(
        &[condition("action", "insert")],
        &[FieldSchemaConstraint {
            field: "position",
            schema: &INSERT_POSITIONS_NODE,
        }],
    ),
    schema_rule(
        &[condition("action", "move")],
        &[FieldSchemaConstraint {
            field: "position",
            schema: &MOVE_POSITIONS_NODE,
        }],
    ),
    schema_rule(
        &[condition("action", "clone")],
        &[FieldSchemaConstraint {
            field: "position",
            schema: &CLONE_POSITIONS_NODE,
        }],
    ),
];

pub(super) const DEBUG_RULES: &[PayloadRule] = &[
    rule(
        &[condition("action", "watch"), condition("operation", "add")],
        &["expression"],
        FieldCardinality::None,
        &[],
    ),
    rule(
        &[
            condition("action", "watch"),
            condition("operation", "remove"),
        ],
        &["watch"],
        FieldCardinality::None,
        &[],
    ),
];

pub(crate) const EVENT_KINDS: &[&str] = &[
    "browser.notification",
    "browser.session-disconnected",
    "browser.dom-mutation",
    "network.response",
];

pub(super) const NATIVE_COMMAND_SPECS: &[NativeCommandSpec] = &[
    command_with_rules(
        "events",
        NativeRoute::Events,
        &[
            FieldSpec { default: DefaultValue::String("read"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["read", "wait"], bounds: NO_BOUNDS }, ..FieldSpec::new("action", ScalarType::String, "Read a page or wait for the first matching event.") },
            FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { min_length: Some(1), max_length: Some(20), ..NO_BOUNDS } }, ..FieldSpec::new("after", ScalarType::String, "Decimal event ID (exclusive); 0 replays retained history. Without it, start at the live tail.") },
            FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { min_length: Some(1), max_length: Some(64), ..NO_BOUNDS } }, ..FieldSpec::new("stream_id", ScalarType::String, "Required with a nonzero resume cursor; pass streamId from the previous result.") },
            FieldSpec { schema: SchemaNode::Array { items: &SchemaNode::Scalar { kind: ScalarType::String, enum_values: EVENT_KINDS, bounds: NO_BOUNDS }, min_items: None, max_items: Some(8) }, ..FieldSpec::new("kinds", ScalarType::Any, "Match any of these event kinds.") },
            FieldSpec { schema: SchemaNode::Array { items: &SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { min_length: Some(1), max_length: Some(512), ..NO_BOUNDS } }, min_items: None, max_items: Some(8) }, ..FieldSpec::new("origins", ScalarType::Any, "Match any of these HTTP(S) origins.") },
            FieldSpec { default: DefaultValue::Integer(16), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(32.0), ..NO_BOUNDS } }, ..FieldSpec::new("limit", ScalarType::Integer, "Maximum events per page.") },
            FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(30000.0), ..NO_BOUNDS } }, ..FieldSpec::new("wait_ms", ScalarType::Integer, "Maximum long-poll time in milliseconds (wait only).") },
        ],
        &[],
        &[
            forbid_rule(&[condition("action", "read")], &["wait_ms"]),
            default_rule(&[condition("action", "wait")], &[FieldDefaultConstraint {
                field: "wait_ms",
                value: DefaultValue::Integer(10_000),
            }]),
        ],
        meta("action=read; live tail; limit=16; wait_ms=10000 for wait", "limit=1..32; wait_ms=1..30000; 8 filters per field; 1 MiB of event data", "owner-scoped; event URLs and notification content may be sensitive", r#"{"action":"read","after":"0","kinds":["browser.notification"]}"#),
    ),
    command_with_rules(
        "tab-resource",
        NativeRoute::TabResource,
        &[
            FieldSpec { default: DefaultValue::String("status"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["status","get-policy","set-policy","clear-policy","freeze","thaw","discard","restore","list-discarded"], bounds: NO_BOUNDS }, ..FieldSpec::new("action", ScalarType::String, "Tab resource operation.") },
            FieldSpec { schema: STRING_OR_INTEGER_NODE, ..FieldSpec::new("target", ScalarType::Any, "Live tab ID, label, or zero-based index. Defaults to the active tab.") },
            FieldSpec { required_when: RequiredWhen::Equals("action", "restore"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { min_length: Some(1), max_length: Some(128), ..NO_BOUNDS } }, ..FieldSpec::new("resource", ScalarType::String, "Discard handle, used with status or restore.") },
            FieldSpec { required_when: RequiredWhen::Equals("action", "set-policy"), ..FieldSpec::new("frozen", ScalarType::Boolean, "Policy setting; use only with set-policy.") },
        ],
        &[],
        &[
            at_most_one_rule(&[condition("action", "status")], &["target", "resource"]),
            forbid_rule(&[condition("action", "status")], &["frozen"]),
            forbid_rule(&[condition("action", "restore")], &["target", "frozen"]),
            forbid_rule(&[condition("action", "list-discarded")], &["target", "resource", "frozen"]),
            forbid_rule(&[condition("action", "set-policy")], &["resource"]),
            forbid_rule(&[condition("action", "get-policy")], &["resource", "frozen"]),
            forbid_rule(&[condition("action", "clear-policy")], &["resource", "frozen"]),
            forbid_rule(&[condition("action", "freeze")], &["resource", "frozen"]),
            forbid_rule(&[condition("action", "thaw")], &["resource", "frozen"]),
            forbid_rule(&[condition("action", "discard")], &["resource", "frozen"]),
        ],
        meta("action=status; target=active tab", "top-level tabs only; up to 256 outstanding discard handles per session", "mutations may suspend or unload a tab; handles are session-scoped", r#"{"action":"status"}"#),
    ),
    command_with_rules(
        "session",
        NativeRoute::SessionLifecycle,
        &[
            FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["open", "list", "info", "close", "net-check"], bounds: NO_BOUNDS }, ..FieldSpec::new("action", ScalarType::String, "Session lifecycle operation; close stops this browser, not a tab, and retains its profile.") },
            FieldSpec { schema: LAUNCH_NODE, ..FieldSpec::new("launch_options", ScalarType::Any, "Account/profile and launch settings, only for action=open.") },
        ],
        &[],
        &[
            forbid_rule(&[condition("action", "list")], &["launch_options"]),
            forbid_rule(&[condition("action", "info")], &["launch_options"]),
            forbid_rule(&[condition("action", "close")], &["launch_options"]),
            forbid_rule(&[condition("action", "net-check")], &["launch_options"]),
        ],
        meta("action=list; session=default", "owner-scoped; profiles exclusively locked", "browser lifecycle and identity metadata", r#"{"action":"list"}"#),
    ),
    command(
        "identity",
        NativeRoute::Identity,
        &[
            FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list"], bounds: NO_BOUNDS }, ..FieldSpec::new("action", ScalarType::String, "List retained accounts, profiles, and session identities.") },
            FieldSpec { default: DefaultValue::String("all"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["all", "active", "inactive"], bounds: NO_BOUNDS }, ..FieldSpec::new("filter", ScalarType::String, "Filter by live-session status.") },
        ],
        &[],
        meta("action=list; filter=all", "owner-scoped; at most 1024 retained entries per inventory source; truncation reported", "read-only identity metadata", r#"{"action":"list"}"#),
    ),
    command(
        "open",
        NativeRoute::Session,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: LAUNCH_NODE, caveat: "Account and explicit profile are mutually exclusive; launch settings cannot change on a running session.", provenance: "native:launch_options", ..FieldSpec::new("launch_options", ScalarType::Any, "Session launch options.") },
        FieldSpec { schema: EMPTY_OBJECT_NODE, caveat: "Native mode currently requires an empty object.", provenance: "native:context_options", ..FieldSpec::new("context_options", ScalarType::Any, "Reserved context options.") },
        FieldSpec { schema: OPEN_OBSERVE_NODE, provenance: "native:open.observe", ..FieldSpec::new("observe", ScalarType::Any, "Observers armed before initial navigation.") },
        FieldSpec { schema: OPEN_RETURN_NODE, provenance: "native:open.return", ..FieldSpec::new("return", ScalarType::Any, "Optional first observation returned with open.") }
        ],
        &[

        ],
        meta(
            "url omitted opens about:blank; observers disabled; first snapshot omitted",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "navigation and browser/session creation",
            r#"{"url":"about:blank"}"#,
        ),
    ),
    command(
        "goto",
        NativeRoute::Session,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: LAUNCH_NODE, caveat: "Account and explicit profile are mutually exclusive; launch settings cannot change on a running session.", provenance: "native:launch_options", ..FieldSpec::new("launch_options", ScalarType::Any, "Session launch options.") },
        FieldSpec { schema: EMPTY_OBJECT_NODE, caveat: "Native mode currently requires an empty object.", provenance: "native:context_options", ..FieldSpec::new("context_options", ScalarType::Any, "Reserved context options.") },
        FieldSpec { schema: OPEN_OBSERVE_NODE, provenance: "native:open.observe", ..FieldSpec::new("observe", ScalarType::Any, "Observers armed before initial navigation.") },
        FieldSpec { schema: OPEN_RETURN_NODE, provenance: "native:open.return", ..FieldSpec::new("return", ScalarType::Any, "Optional first observation returned with open.") }
        ],
        &[

        ],
        meta(
            "url omitted opens about:blank; alias of open",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "navigation and browser/session creation",
            r#"{"url":"about:blank"}"#,
        ),
    ),
    command(
        "navigate",
        NativeRoute::Session,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: LAUNCH_NODE, caveat: "Account and explicit profile are mutually exclusive; launch settings cannot change on a running session.", provenance: "native:launch_options", ..FieldSpec::new("launch_options", ScalarType::Any, "Session launch options.") },
        FieldSpec { schema: EMPTY_OBJECT_NODE, caveat: "Native mode currently requires an empty object.", provenance: "native:context_options", ..FieldSpec::new("context_options", ScalarType::Any, "Reserved context options.") },
        FieldSpec { schema: OPEN_OBSERVE_NODE, provenance: "native:open.observe", ..FieldSpec::new("observe", ScalarType::Any, "Observers armed before initial navigation.") },
        FieldSpec { schema: OPEN_RETURN_NODE, provenance: "native:open.return", ..FieldSpec::new("return", ScalarType::Any, "Optional first observation returned with open.") }
        ],
        &[

        ],
        meta(
            "url omitted opens about:blank; alias of open",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "navigation and browser/session creation",
            r#"{"url":"about:blank"}"#,
        ),
    ),
    command(
        "back",
        NativeRoute::Navigation,
        &[

        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "browser-history mutation",
            r#"{}"#,
        ),
    ),
    command(
        "forward",
        NativeRoute::Navigation,
        &[

        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "browser-history mutation",
            r#"{}"#,
        ),
    ),
    command(
        "reload",
        NativeRoute::Navigation,
        &[

        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; navigation timeout daemon-configured",
            "navigation mutation",
            r#"{}"#,
        ),
    ),
    command(
        "snapshot",
        NativeRoute::Snapshot,
        &[
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:interactive", ..FieldSpec::new("interactive", ScalarType::Boolean, "Include only interactive nodes.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:urls", ..FieldSpec::new("urls", ScalarType::Boolean, "Include link URLs.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:compact", ..FieldSpec::new("compact", ScalarType::Boolean, "Use compact snapshot formatting.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:all_frames", ..FieldSpec::new("all_frames", ScalarType::Boolean, "Include bounded snapshots for every frame in the active tab.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:deep", ..FieldSpec::new("deep", ScalarType::Boolean, "Include compact actionable shadow-root refs.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") }
        ],
        &[

        ],
        meta(
            "interactive=false; urls=false; compact=false; selected context",
            "serialized output<=2 MiB",
            "read-only page observation",
            r#"{"interactive":true}"#,
        ),
    ),
    command(
        "read",
        NativeRoute::Read,
        &[

        ],
        &[

        ],
        meta(
            "selected context",
            "serialized output<=2 MiB",
            "read-only page text; content may be sensitive",
            r#"{}"#,
        ),
    ),
    command(
        "get",
        NativeRoute::Get,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["title","url","viewport","scroll","content","text","html","value","attr","count","box","styles"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:kind", ..FieldSpec::new("kind", ScalarType::String, "Page property to read.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "attr"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:attr", ..FieldSpec::new("attr", ScalarType::String, "Attribute name for kind=attr.") }
        ],
        &[
        contract("text", &["selector"]),
        contract("html", &["selector"]),
        contract("value", &["selector"]),
        contract("attr", &["selector","attr"]),
        contract("count", &["selector"]),
        contract("box", &["selector"]),
        contract("styles", &["selector"])
        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; result daemon-bounded",
            "read-only page observation",
            r#"{"kind":"title"}"#,
        ),
    ),
    command(
        "eval",
        NativeRoute::Evaluate,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(1000000) } }, caveat: "Arbitrary page-realm execution.", provenance: "native:expression", ..FieldSpec::new("expression", ScalarType::String, "JavaScript expression evaluated in the selected realm.") }
        ],
        &[

        ],
        meta(
            "await promise; ownership=none; selected context",
            "HTTP payload<=1,000,000 bytes; result runtime-bounded",
            "arbitrary page-realm execution",
            r#"{"expression":"1+1"}"#,
        ),
    ),
    command(
        "click",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:new_tab", ..FieldSpec::new("new_tab", ScalarType::Boolean, "Wait for and activate a newly opened tab.") }
        ],
        &[

        ],
        meta(
            "selected context; humanization enabled unless configured off",
            "HTTP payload<=1,000,000 bytes; actor admission<=64",
            "trusted standard BiDi pointer input",
            r#"{"selector":"body"}"#,
        ),
    ),
    command(
        "dblclick",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context; humanization enabled unless configured off",
            "HTTP payload<=1,000,000 bytes; actor admission<=64",
            "trusted standard BiDi pointer input",
            r#"{"selector":"body"}"#,
        ),
    ),
    command(
        "hover",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context; humanization enabled unless configured off",
            "HTTP payload<=1,000,000 bytes; actor admission<=64",
            "trusted standard BiDi pointer input",
            r#"{"selector":"body"}"#,
        ),
    ),
    command(
        "focus",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; bounded native Tab traversal",
            "trusted standard BiDi keyboard focus traversal",
            r#"{"selector":"body"}"#,
        ),
    ),
    command(
        "fill",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(10000) } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Text entered with standard BiDi keyboard actions.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:delay_ms", ..FieldSpec::new("delay_ms", ScalarType::Integer, "Explicit pause after each Unicode scalar in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload/text<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"selector":"input","text":"x"}"#,
        ),
    ),
    command(
        "type",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(10000) } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Text entered with standard BiDi keyboard actions.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:delay_ms", ..FieldSpec::new("delay_ms", ScalarType::Integer, "Explicit pause after each Unicode scalar in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload/text<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"selector":"input","text":"x"}"#,
        ),
    ),
    command(
        "select",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(1) }, provenance: "native:values", ..FieldSpec::new("values", ScalarType::Any, "Single option value, label, or text.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi element interaction",
            r#"{"selector":"select","values":["x"]}"#,
        ),
    ),
    command(
        "check",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi element interaction",
            r#"{"selector":"input"}"#,
        ),
    ),
    command(
        "uncheck",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi element interaction",
            r#"{"selector":"input"}"#,
        ),
    ),
    command(
        "scrollintoview",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi interaction",
            r#"{"selector":"body"}"#,
        ),
    ),
    command(
        "upload",
        NativeRoute::Element,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(16) }, provenance: "native:files", ..FieldSpec::new("files", ScalarType::Any, "Local file paths assigned through standard BiDi.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes; engine filesystem policy applies",
            "explicit sensitive file-input mutation",
            r#"{"selector":"input","files":["/tmp/file.txt"]}"#,
        ),
    ),
    command(
        "press",
        NativeRoute::Keyboard,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(256) } }, provenance: "native:key", ..FieldSpec::new("key", ScalarType::String, "WebDriver key name, scalar, or bounded chord.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") }
        ],
        &[

        ],
        meta(
            "active element in selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"key":"Enter"}"#,
        ),
    ),
    command(
        "key",
        NativeRoute::Keyboard,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(256) } }, provenance: "native:key", ..FieldSpec::new("key", ScalarType::String, "WebDriver key name, scalar, or bounded chord.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") }
        ],
        &[

        ],
        meta(
            "alias of press",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"key":"Enter"}"#,
        ),
    ),
    command(
        "keydown",
        NativeRoute::Keyboard,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(256) } }, provenance: "native:key", ..FieldSpec::new("key", ScalarType::String, "WebDriver key name or scalar.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"key":"Shift"}"#,
        ),
    ),
    command(
        "keyup",
        NativeRoute::Keyboard,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(256) } }, provenance: "native:key", ..FieldSpec::new("key", ScalarType::String, "WebDriver key name or scalar.") }
        ],
        &[

        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"key":"Shift"}"#,
        ),
    ),
    command(
        "keyboard",
        NativeRoute::Keyboard,
        &[
        FieldSpec { default: DefaultValue::String("type"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["type","inserttext"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(10000) } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Text entered with standard BiDi keyboard actions.") }
        ],
        &[

        ],
        meta(
            "selected context; action=type or inserttext",
            "HTTP payload/text<=1,000,000 bytes",
            "trusted standard BiDi keyboard input",
            r#"{"action":"type","text":"x"}"#,
        ),
    ),
    command(
        "drag",
        NativeRoute::Drag,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:source", ..FieldSpec::new("source", ScalarType::String, "Source selector or retained reference.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:target", ..FieldSpec::new("target", ScalarType::String, "Drop-target selector or retained reference.") }
        ],
        &[

        ],
        meta(
            "selected context; humanized pointer path",
            "HTTP payload<=1,000,000 bytes",
            "trusted standard BiDi pointer/HTML5 drop input",
            r#"{"source":"body","target":"html"}"#,
        ),
    ),
    command(
        "scroll",
        NativeRoute::Scroll,
        &[
        FieldSpec { default: DefaultValue::String("down"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["up","down","left","right"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:direction", ..FieldSpec::new("direction", ScalarType::String, "Wheel-scroll direction.") },
        FieldSpec { default: DefaultValue::Integer(500), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(MAX_SAFE_INTEGER), min_length: None, max_length: None } }, provenance: "native:amount", ..FieldSpec::new("amount", ScalarType::Integer, "Target distance in CSS pixels, ignored if notches is supplied.") },
        FieldSpec { default: DefaultValue::String("mouse"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["mouse","touchpad"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:device", ..FieldSpec::new("device", ScalarType::String, "Mouse notches or a touchpad pixel pan. Touchpad requires pipe mode.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(64.0), min_length: None, max_length: None } }, provenance: "native:notches", ..FieldSpec::new("notches", ScalarType::Integer, "Exact notch count instead of a pixel target; requires a mouse in pipe mode.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") }
        ],
        &[

        ],
        meta(
            "mouse; target 500 CSS pixels in selected context",
            "up to 64 notches per request and 3 mouse batches",
            "trusted native wheel or pan in pipe mode; stock pixel wheel fallback on WebSocket",
            r#"{"direction":"down","amount":100}"#,
        ),
    ),
    command(
        "mouse",
        NativeRoute::Mouse,
        &[
        FieldSpec { default: DefaultValue::String("move"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["move","down","up","wheel"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "move"), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:x", ..FieldSpec::new("x", ScalarType::Integer, "Viewport x coordinate.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "move"), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:y", ..FieldSpec::new("y", ScalarType::Integer, "Viewport y coordinate.") },
        FieldSpec { required_when: RequiredWhen::In("action", &["down", "up"]), default: DefaultValue::String("left"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["left","middle","right"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:button", ..FieldSpec::new("button", ScalarType::String, "Mouse button.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "wheel"), default: DefaultValue::Number(0.0), schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(MIN_SAFE_INTEGER), maximum: Some(MAX_SAFE_INTEGER), min_length: None, max_length: None } }, provenance: "native:dx", ..FieldSpec::new("dx", ScalarType::Number, "Horizontal wheel delta; fractional values are rounded.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "wheel"), default: DefaultValue::Number(0.0), schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(MIN_SAFE_INTEGER), maximum: Some(MAX_SAFE_INTEGER), min_length: None, max_length: None } }, provenance: "native:dy", ..FieldSpec::new("dy", ScalarType::Number, "Vertical wheel delta; fractional values are rounded.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") }
        ],
        &[
        contract("move", &["x","y"])
        ],
        meta(
            "button=left; dx=0",
            "HTTP payload<=1,000,000 bytes; finite coordinates/deltas",
            "trusted standard BiDi pointer input",
            r#"{"action":"move","x":1,"y":1}"#,
        ),
    ),
    command_with_rules(
        "wait",
        NativeRoute::Wait,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:ms", ..FieldSpec::new("ms", ScalarType::Integer, "Direct sleep duration in milliseconds.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Text awaited in document body.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["domcontentloaded","load","networkidle"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:load", ..FieldSpec::new("load", ScalarType::String, "Document load state.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(1000000) } }, provenance: "native:fn", ..FieldSpec::new("fn", ScalarType::String, "JavaScript predicate.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["attached","detached","visible","hidden"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:state", ..FieldSpec::new("state", ScalarType::String, "Selector state.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") }
        ],
        &[

        ],
        WAIT_RULES,
        meta(
            "selected context; daemon timeout ceiling",
            "HTTP payload<=1,000,000 bytes; finite nonnegative wait",
            "read-only synchronization; fn executes page code",
            r#"{"ms":1}"#,
        ),
    ),
    command(
        "find",
        NativeRoute::Find,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["role","text","label","testid","button","link","textbox","checkbox","radio","combobox"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:kind", ..FieldSpec::new("kind", ScalarType::String, "Finder strategy or role.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:query", ..FieldSpec::new("query", ScalarType::String, "Role/name text or selector query.") },
        FieldSpec { default: DefaultValue::String("text"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["text","click","hover","focus","check","uncheck","fill","type","select"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Accessible-name filter.") },
        FieldSpec { required_when: RequiredWhen::In("action", &["fill", "type"]), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:value", ..FieldSpec::new("value", ScalarType::String, "Text supplied to fill/type.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "select"), schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(1) }, provenance: "native:values", ..FieldSpec::new("values", ScalarType::Any, "Single option value, label, or text.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:exact", ..FieldSpec::new("exact", ScalarType::Boolean, "Require an exact accessible-name match.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:all_frames", ..FieldSpec::new("all_frames", ScalarType::Boolean, "Search every frame in the active tab.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:deep", ..FieldSpec::new("deep", ScalarType::Boolean, "Search actionable open and closed shadow-root controls.") }
        ],
        &[
        contract("fill", &["value"]),
        contract("type", &["value"]),
        contract("select", &["values"])
        ],
        meta(
            "selected context",
            "HTTP payload<=1,000,000 bytes",
            "observation or trusted interaction according to action",
            r#"{"kind":"text","query":"x","action":"text"}"#,
        ),
    ),
    command(
        "screenshot",
        NativeRoute::Screenshot,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:full", ..FieldSpec::new("full", ScalarType::Boolean, "Capture document rather than viewport.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { default: DefaultValue::String("png"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["png","jpg","jpeg"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:format", ..FieldSpec::new("format", ScalarType::String, "Image format.") },
        FieldSpec { required_when: RequiredWhen::In("format", &["jpg", "jpeg"]), default: DefaultValue::Integer(85), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(100.0), min_length: None, max_length: None } }, provenance: "native:quality", ..FieldSpec::new("quality", ScalarType::Integer, "JPEG quality percentage.") }
        ],
        &[

        ],
        meta(
            "format=png; viewport; private temporary file when path omitted",
            "decoded image<=16 MiB; file mode 0600",
            "pixel capture may contain sensitive page content",
            r#"{"path":"/tmp/agentfox-shot.png"}"#,
        ),
    ),
    command(
        "website-scroll-snapshot",
        NativeRoute::PackedCapture,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:output_dir", ..FieldSpec::new("output_dir", ScalarType::String, "Output root directory.") },
        FieldSpec { default: DefaultValue::Integer(256), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(8192.0), min_length: None, max_length: None } }, provenance: "native:steps", ..FieldSpec::new("steps", ScalarType::Integer, "Maximum captured wheel steps.") },
        FieldSpec { default: DefaultValue::Integer(80), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(100000.0), min_length: None, max_length: None } }, provenance: "native:distance", ..FieldSpec::new("distance", ScalarType::Integer, "Wheel delta per step.") },
        FieldSpec { default: DefaultValue::Integer(80), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(30000.0), min_length: None, max_length: None } }, provenance: "native:delay_ms", ..FieldSpec::new("delay_ms", ScalarType::Integer, "Delay between scroll and capture.") },
        FieldSpec { default: DefaultValue::Integer(8), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(64.0), min_length: None, max_length: None } }, provenance: "native:tail_frames", ..FieldSpec::new("tail_frames", ScalarType::Integer, "Settling frames after the last movement.") },
        FieldSpec { default: DefaultValue::Integer(500), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(60000.0), min_length: None, max_length: None } }, provenance: "native:asset_wait_ms", ..FieldSpec::new("asset_wait_ms", ScalarType::Integer, "Visible-asset wait budget.") },
        FieldSpec { default: DefaultValue::String("jpeg"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["png","jpg","jpeg"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:frame_format", ..FieldSpec::new("frame_format", ScalarType::String, "Individual frame format.") },
        FieldSpec { default: DefaultValue::Integer(85), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(100.0), min_length: None, max_length: None } }, provenance: "native:frame_quality", ..FieldSpec::new("frame_quality", ScalarType::Integer, "JPEG frame quality.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(21600.0), min_length: None, max_length: None } }, provenance: "native:operation_timeout_seconds", ..FieldSpec::new("operation_timeout_seconds", ScalarType::Number, "HTTP request timeout override for packed capture.") },
        FieldSpec { default: DefaultValue::Integer(3), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(12.0), min_length: None, max_length: None } }, provenance: "native:columns", ..FieldSpec::new("columns", ScalarType::Integer, "Contact-sheet columns.") },
        FieldSpec { default: DefaultValue::Integer(12), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(64.0), min_length: None, max_length: None } }, provenance: "native:frames_per_sheet", ..FieldSpec::new("frames_per_sheet", ScalarType::Integer, "Frames per contact sheet; zero disables sheets.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(320.0), maximum: Some(7680.0), min_length: None, max_length: None } }, provenance: "native:viewport_width", ..FieldSpec::new("viewport_width", ScalarType::Integer, "Capture viewport width.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(240.0), maximum: Some(4320.0), min_length: None, max_length: None } }, provenance: "native:viewport_height", ..FieldSpec::new("viewport_height", ScalarType::Integer, "Capture viewport height.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:preload_assets", ..FieldSpec::new("preload_assets", ScalarType::Boolean, "Preflight scrolling to request lazy assets.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:overview", ..FieldSpec::new("overview", ScalarType::Boolean, "Create overview output.") },
        FieldSpec { default: DefaultValue::String("down"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["up","down"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:direction", ..FieldSpec::new("direction", ScalarType::String, "Vertical capture direction.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:labels", ..FieldSpec::new("labels", ScalarType::Boolean, "Draw frame labels.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:keep_frames", ..FieldSpec::new("keep_frames", ScalarType::Boolean, "Retain individual frames.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained @eN element reference.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(120000.0), min_length: None, max_length: None } }, provenance: "native:initial_wait_ms", ..FieldSpec::new("initial_wait_ms", ScalarType::Integer, "Initial page wait.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:sync_viewport", ..FieldSpec::new("sync_viewport", ScalarType::Boolean, "Temporarily resize the viewport (page-visible).") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:reload", ..FieldSpec::new("reload", ScalarType::Boolean, "Reload before capture.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:dismiss_cookie_banners", ..FieldSpec::new("dismiss_cookie_banners", ScalarType::Boolean, "Temporarily hide a cookie banner without consenting (page-visible).") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:force_reveal_hidden", ..FieldSpec::new("force_reveal_hidden", ScalarType::Boolean, "Temporarily reveal one hidden application shell (page-visible).") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:start_top", ..FieldSpec::new("start_top", ScalarType::Boolean, "Reset scroll target to top.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:fresh_url_capture", ..FieldSpec::new("fresh_url_capture", ScalarType::Boolean, "Mark a newly navigated capture.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:frame_dir", ..FieldSpec::new("frame_dir", ScalarType::String, "Individual-frame directory.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:manifest_path", ..FieldSpec::new("manifest_path", ScalarType::String, "Capture-manifest path.") }
        ],
        &[

        ],
        meta(
            "steps=256; distance=80; delay=80 ms; JPEG frames",
            "steps<=8192; tail_frames<=64; operation timeout<=21600 seconds",
            "trusted wheel capture; pixels/URLs may be sensitive",
            r#"{"path":"/tmp/agentfox-capture.png","steps":1}"#,
        ),
    ),
    command(
        "pdf",
        NativeRoute::Pdf,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:background", ..FieldSpec::new("background", ScalarType::Boolean, "Print backgrounds.") },
        FieldSpec { schema: MARGIN_NODE, provenance: "native:margin", ..FieldSpec::new("margin", ScalarType::Any, "BiDi print margin object.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["portrait","landscape"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:orientation", ..FieldSpec::new("orientation", ScalarType::String, "Page orientation.") },
        FieldSpec { schema: PAGE_NODE, provenance: "native:page", ..FieldSpec::new("page", ScalarType::Any, "BiDi page size object.") },
        FieldSpec { schema: SchemaNode::Array { items: &STRING_OR_INTEGER_NODE, min_items: None, max_items: None }, provenance: "bidi:browsingContext.print.pageRanges", ..FieldSpec::new("pageRanges", ScalarType::Any, "Page range strings or nonnegative page numbers.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(0.1), maximum: Some(2.0), min_length: None, max_length: None } }, provenance: "native:scale", ..FieldSpec::new("scale", ScalarType::Number, "Print scale.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:shrinkToFit", ..FieldSpec::new("shrinkToFit", ScalarType::Boolean, "Shrink content to page.") }
        ],
        &[

        ],
        meta(
            "native engine print defaults",
            "decoded PDF<=64 MiB; file mode 0600",
            "capture may contain sensitive page content",
            r#"{"path":"/tmp/agentfox.pdf"}"#,
        ),
    ),
    command(
        "set",
        NativeRoute::Set,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["viewport","geo","offline","headers"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:kind", ..FieldSpec::new("kind", ScalarType::String, "Implemented native emulation setting discriminator.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "viewport"), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(7680.0), min_length: None, max_length: None } }, provenance: "native:width", ..FieldSpec::new("width", ScalarType::Integer, "Viewport width.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "viewport"), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(4320.0), min_length: None, max_length: None } }, provenance: "native:height", ..FieldSpec::new("height", ScalarType::Integer, "Viewport height.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(1e-06), maximum: Some(10.0), min_length: None, max_length: None } }, provenance: "native:scale", ..FieldSpec::new("scale", ScalarType::Number, "Optional device pixel ratio for viewport mode.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "geo"), schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(-90.0), maximum: Some(90.0), min_length: None, max_length: None } }, provenance: "native:lat", ..FieldSpec::new("lat", ScalarType::Number, "Latitude.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "geo"), schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(-180.0), maximum: Some(180.0), min_length: None, max_length: None } }, provenance: "native:lng", ..FieldSpec::new("lng", ScalarType::Number, "Longitude.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "offline"), default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:enabled", ..FieldSpec::new("enabled", ScalarType::Boolean, "Offline mode.") },
        FieldSpec { required_when: RequiredWhen::Equals("kind", "headers"), schema: STRING_MAP_NODE, provenance: "native:headers", ..FieldSpec::new("headers", ScalarType::Any, "String-to-string extra headers.") }
        ],
        &[
        contract("viewport", &["width","height"]),
        contract("geo", &["lat","lng"]),
        contract("headers", &["headers"])
        ],
        meta(
            "kind-specific native defaults",
            "HTTP payload<=1,000,000 bytes; viewport width=1..7680 and height=1..4320; scale>0..10; finite coordinates",
            "explicit emulation/browser-state mutation",
            r#"{"kind":"offline","enabled":false}"#,
        ),
    ),
    command(
        "tab-list",
        NativeRoute::Tabs,
        &[

        ],
        &[

        ],
        meta(
            "all browser contexts",
            "inventory bounded by browser contexts",
            "read-only native tab state",
            r#"{}"#,
        ),
    ),
    command(
        "tab-new",
        NativeRoute::Tabs,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:label", ..FieldSpec::new("label", ScalarType::String, "Optional stable tab label.") }
        ],
        &[

        ],
        meta(
            "url=about:blank",
            "HTTP payload<=1,000,000 bytes",
            "native tab-state mutation",
            r#"{"url":"about:blank"}"#,
        ),
    ),
    command(
        "tab-switch",
        NativeRoute::Tabs,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:target", ..FieldSpec::new("target", ScalarType::String, "Tab index, ID, or label.") }
        ],
        &[

        ],
        meta(
            "none",
            "target must resolve to an existing tab",
            "native tab selection mutation",
            r#"{"target":"0"}"#,
        ),
    ),
    command(
        "tab-close",
        NativeRoute::Tabs,
        &[
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:target", ..FieldSpec::new("target", ScalarType::String, "Tab index, ID, or label; current tab when absent.") }
        ],
        &[

        ],
        meta(
            "target=current tab",
            "target must resolve to an existing tab",
            "destructive native tab mutation",
            r#"{}"#,
        ),
    ),
    command(
        "frame",
        NativeRoute::Frame,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:target", ..FieldSpec::new("target", ScalarType::String, "Frame index, ID, name, URL fragment, parent, or top.") }
        ],
        &[

        ],
        meta(
            "top selected after navigation",
            "frame inventory/context bounded",
            "browser selection state; no hard process-isolation claim",
            r#"{"target":"top"}"#,
        ),
    ),
    command(
        "dialog",
        NativeRoute::Dialog,
        &[
        FieldSpec { default: DefaultValue::String("status"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["status","accept","dismiss"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(16384) } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Optional prompt text supplied on accept.") }
        ],
        &[

        ],
        meta(
            "action=status",
            "one active prompt per selected context",
            "native prompt control",
            r#"{"action":"status"}"#,
        ),
    ),
    command(
        "cookies",
        NativeRoute::Cookies,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","export","import","set","clear"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "set"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Cookie name.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "set"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Sensitive cookie value.", provenance: "native:value", ..FieldSpec::new("value", ScalarType::String, "Cookie value.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:domain", ..FieldSpec::new("domain", ScalarType::String, "Cookie domain filter or assignment.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Cookie path; for export this is the private output file.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Cookie path or export output path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:cookie_path", ..FieldSpec::new("cookie_path", ScalarType::String, "Optional cookie-path filter during export.") },
        FieldSpec { default: DefaultValue::String("json"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["json","netscape"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:format", ..FieldSpec::new("format", ScalarType::String, "Export format; Netscape output is directly usable by curl.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:source_origin", ..FieldSpec::new("source_origin", ScalarType::String, "Storage-key source origin.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:user_context", ..FieldSpec::new("user_context", ScalarType::String, "BiDi user-context ID.") },
        FieldSpec { default: DefaultValue::Integer(1024), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(4096.0), min_length: None, max_length: None } }, provenance: "native:max_cookies", ..FieldSpec::new("max_cookies", ScalarType::Integer, "Maximum returned cookies.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "import"), schema: SchemaNode::Array { items: &COOKIE_IMPORT_NODE, min_items: None, max_items: Some(1024) }, provenance: "native:cookies", ..FieldSpec::new("cookies", ScalarType::Any, "Typed cookies imported through standard BiDi.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:secure", ..FieldSpec::new("secure", ScalarType::Boolean, "Optional secure cookie flag.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:expiry", ..FieldSpec::new("expiry", ScalarType::Integer, "Optional positive cookie expiry timestamp in seconds.") }
        ],
        &[
        contract("export", &["path"]),
        contract("import", &["cookies"]),
        contract("set", &["name","value"])
        ],
        meta(
            "action=list; sensitive=false; path=/; format=json",
            "cookies<=4096; payload<=1,000,000 bytes; export mode 0600",
            "partition-aware sensitive state read/mutation",
            r#"{"action":"list"}"#,
        ),
    ),
    command_with_rules(
        "storage",
        NativeRoute::Storage,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["local","session","all","indexeddb","cache","opfs","workers"], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:area", ..FieldSpec::new("area", ScalarType::String, "Storage subsystem.") },
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","inspect","get","set","clear","delete-db","delete","put","delete-cache","delete-entry","read","write","mkdir","move","persist","unregister","update"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Must be a string for local/session areas.", provenance: "native:key", ..FieldSpec::new("key", ScalarType::Any, "Web Storage string key or arbitrary JSON IndexedDB key.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Must be a string for local/session areas.", provenance: "native:value", ..FieldSpec::new("value", ScalarType::Any, "Web Storage value.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:database", ..FieldSpec::new("database", ScalarType::String, "IndexedDB database name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:store", ..FieldSpec::new("store", ScalarType::String, "IndexedDB object store name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:record", ..FieldSpec::new("record", ScalarType::Any, "Arbitrary JSON IndexedDB record.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Operation-specific resource name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:body", ..FieldSpec::new("body", ScalarType::String, "Bounded request or response body text.") },
        FieldSpec { default: DefaultValue::Integer(200), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(200.0), maximum: Some(599.0), min_length: None, max_length: None } }, provenance: "native:status", ..FieldSpec::new("status", ScalarType::Integer, "Cache Storage response status code.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Operation-specific private output or OPFS path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:content", ..FieldSpec::new("content", ScalarType::String, "Bounded file content written to OPFS.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:scope", ..FieldSpec::new("scope", ScalarType::String, "Service-worker or forensic scope identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:from", ..FieldSpec::new("from", ScalarType::String, "Source OPFS path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:to", ..FieldSpec::new("to", ScalarType::String, "Destination path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(256) }, provenance: "native:contexts", ..FieldSpec::new("contexts", ScalarType::Any, "Browsing-context identifiers within the active tab.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:all_frames", ..FieldSpec::new("all_frames", ScalarType::Boolean, "Apply the operation to all frames in the active tab.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:include_bodies", ..FieldSpec::new("include_bodies", ScalarType::Boolean, "Include bounded body content when sensitive access permits it.") },
        FieldSpec { default: DefaultValue::Integer(16), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(32.0), min_length: None, max_length: None } }, provenance: "native:max_databases", ..FieldSpec::new("max_databases", ScalarType::Integer, "Maximum IndexedDB databases inspected.") },
        FieldSpec { default: DefaultValue::Integer(32), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(64.0), min_length: None, max_length: None } }, provenance: "native:max_stores", ..FieldSpec::new("max_stores", ScalarType::Integer, "Maximum object stores inspected per database.") },
        FieldSpec { default: DefaultValue::Integer(256), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1000.0), min_length: None, max_length: None } }, provenance: "native:max_records", ..FieldSpec::new("max_records", ScalarType::Integer, "Maximum IndexedDB records inspected.") },
        FieldSpec { default: DefaultValue::Integer(16), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(32.0), min_length: None, max_length: None } }, provenance: "native:max_caches", ..FieldSpec::new("max_caches", ScalarType::Integer, "Maximum Cache Storage caches inspected.") },
        FieldSpec { default: DefaultValue::Integer(256), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1000.0), min_length: None, max_length: None } }, provenance: "native:max_entries", ..FieldSpec::new("max_entries", ScalarType::Integer, "Maximum retained or returned entries.") },
        FieldSpec { default: DefaultValue::Integer(256), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1000.0), min_length: None, max_length: None } }, provenance: "native:max_files", ..FieldSpec::new("max_files", ScalarType::Integer, "Maximum OPFS entries inspected.") },
        FieldSpec { default: DefaultValue::Integer(8), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(16.0), min_length: None, max_length: None } }, provenance: "native:max_file_depth", ..FieldSpec::new("max_file_depth", ScalarType::Integer, "Maximum recursive OPFS directory depth.") },
        FieldSpec { default: DefaultValue::Integer(32), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(64.0), min_length: None, max_length: None } }, provenance: "native:max_workers", ..FieldSpec::new("max_workers", ScalarType::Integer, "Maximum service-worker registrations inspected.") },
        FieldSpec { default: DefaultValue::Integer(4194304), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(8388608.0), min_length: None, max_length: None } }, provenance: "native:max_bytes", ..FieldSpec::new("max_bytes", ScalarType::Integer, "Maximum bytes accepted or returned.") },
        FieldSpec { default: DefaultValue::Integer(1048576), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1048576.0), min_length: None, max_length: None } }, provenance: "native:max_item_bytes", ..FieldSpec::new("max_item_bytes", ScalarType::Integer, "Maximum sensitive bytes retained for one storage item.") }
        ],
        &[],
        STORAGE_RULES,
        meta(
            "action=list; sensitive=false; all_frames=false",
            "databases<=32; stores<=64; records/files<=1000; depth<=16; workers<=64; item<=1 MiB; graph<=8 MiB",
            "bounded sensitive storage read/mutation",
            r#"{"area":"local","action":"list"}"#,
        ),
    ),
    command_with_rules(
        "network",
        NativeRoute::Network,
        &[
        FieldSpec { schema: adblock::SHIELDS_NODE, provenance: "native:network.adblock", ..FieldSpec::new("shield", ScalarType::Any, "Shield policy, list, and journal options for action=adblock.") },
        FieldSpec { default: DefaultValue::String("status"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["start","status","list","get","clear","stop","export","intercept","remove-intercept","continue","continue-response","respond","fail","auth","cache","http-send","http-replay","websocket-send","websocket-inject","eventsource-inject","shape","adblock"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:request", ..FieldSpec::new("request", ScalarType::String, "WebDriver BiDi or retained network request identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:intercept", ..FieldSpec::new("intercept", ScalarType::String, "WebDriver BiDi network intercept identifier.") },
        FieldSpec { default: DefaultValue::ArrayString(&["beforeRequestSent"]), schema: SchemaNode::Array { items: &INTERCEPT_PHASE_NODE, min_items: Some(1), max_items: Some(3) }, provenance: "native:phases", ..FieldSpec::new("phases", ScalarType::Any, "Nonempty WebDriver BiDi interception phases.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(1024) } }, provenance: "native:reason_phrase", ..FieldSpec::new("reason_phrase", ScalarType::String, "HTTP response reason phrase.") },
        FieldSpec { schema: SchemaNode::Array { items: &URL_PATTERN_NODE, min_items: None, max_items: Some(256) }, provenance: "native:url_patterns", ..FieldSpec::new("url_patterns", ScalarType::Any, "WebDriver BiDi URL patterns selected for interception.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:url", ..FieldSpec::new("url", ScalarType::String, "Absolute or browser-supported navigation URL.") },
        FieldSpec { default: DefaultValue::String("GET"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(32) } }, provenance: "native:method", ..FieldSpec::new("method", ScalarType::String, "Operation or HTTP method name.") },
        FieldSpec { schema: HTTP_HEADER_MAP_NODE, provenance: "native:headers", ..FieldSpec::new("headers", ScalarType::Any, "Bounded string HTTP header map.") },
        FieldSpec { schema: TEXT_OR_BYTES_VALUE_NODE, provenance: "native:body", ..FieldSpec::new("body", ScalarType::Any, "HTTP-send text or standard BiDi response BytesValue.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(100.0), maximum: Some(999.0), min_length: None, max_length: None } }, provenance: "native:status_code", ..FieldSpec::new("status_code", ScalarType::Integer, "HTTP response status code.") },
        FieldSpec { default: DefaultValue::String("provideCredentials"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["default","cancel","provideCredentials"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:auth_action", ..FieldSpec::new("auth_action", ScalarType::String, "Authentication challenge response mode.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:username", ..FieldSpec::new("username", ScalarType::String, "HTTP authentication username.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Sensitive credential.", provenance: "native:password", ..FieldSpec::new("password", ScalarType::String, "HTTP authentication password.") },
        FieldSpec { default: DefaultValue::String("default"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["default","bypass","cache"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:behavior", ..FieldSpec::new("behavior", ScalarType::String, "Browser HTTP cache behavior.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:capture_bodies", ..FieldSpec::new("capture_bodies", ScalarType::Boolean, "Retain bounded HTTP request and response bodies; defaults to true for start.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:capture_streams", ..FieldSpec::new("capture_streams", ScalarType::Boolean, "Retain bounded WebSocket and EventSource events.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:retain_bodies", ..FieldSpec::new("retain_bodies", ScalarType::Boolean, "Keep captured network bodies after monitoring stops.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:include_bodies", ..FieldSpec::new("include_bodies", ScalarType::Boolean, "Include bounded body content when sensitive access permits it; defaults to true for get.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Integer(512), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(2048.0), min_length: None, max_length: None } }, provenance: "native:max_entries", ..FieldSpec::new("max_entries", ScalarType::Integer, "Maximum retained or returned entries.") },
        FieldSpec { default: DefaultValue::Integer(1048576), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1048576.0), min_length: None, max_length: None } }, provenance: "native:max_body_bytes", ..FieldSpec::new("max_body_bytes", ScalarType::Integer, "Maximum retained bytes for each network body.") },
        FieldSpec { default: DefaultValue::Integer(1048576), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(1048576.0), min_length: None, max_length: None } }, provenance: "native:max_stream_payload_bytes", ..FieldSpec::new("max_stream_payload_bytes", ScalarType::Integer, "Maximum retained bytes for one stream event.") },
        FieldSpec { default: DefaultValue::Integer(100), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(512.0), min_length: None, max_length: None } }, provenance: "native:limit", ..FieldSpec::new("limit", ScalarType::Integer, "Maximum records returned by this operation.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:offset", ..FieldSpec::new("offset", ScalarType::Integer, "Zero-based pagination or byte offset.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:socket", ..FieldSpec::new("socket", ScalarType::String, "Opaque retained WebSocket identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(4294967295.0), min_length: None, max_length: None } }, provenance: "native:serial", ..FieldSpec::new("serial", ScalarType::Integer, "Positive synthetic stream event serial number.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:source", ..FieldSpec::new("source", ScalarType::String, "Operation-specific source identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(20) } }, provenance: "native:channel", ..FieldSpec::new("channel", ScalarType::String, "Opaque browser stream channel identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:source_context", ..FieldSpec::new("source_context", ScalarType::String, "Source browsing context for synthetic stream input.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(1048576) } }, provenance: "native:text", ..FieldSpec::new("text", ScalarType::String, "Bounded trusted-input or synthetic stream text.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(1048576) } }, provenance: "native:data", ..FieldSpec::new("data", ScalarType::String, "Bounded synthetic stream payload text.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(2097152) } }, provenance: "native:base64", ..FieldSpec::new("base64", ScalarType::String, "base64.") },
        FieldSpec { default: DefaultValue::String("message"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(1024) } }, provenance: "native:event", ..FieldSpec::new("event", ScalarType::String, "Synthetic event type or journal event filter.") },
        FieldSpec { default: DefaultValue::String(""), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(4096) } }, provenance: "native:id", ..FieldSpec::new("id", ScalarType::String, "Event identifier.") },
        FieldSpec { default: DefaultValue::String("status"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["start","status","stop"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:mode", ..FieldSpec::new("mode", ScalarType::String, "Start, status, or stop mode for browser HTTP shaping.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(60000.0), min_length: None, max_length: None } }, provenance: "native:latency_ms", ..FieldSpec::new("latency_ms", ScalarType::Integer, "HTTP shaping latency in milliseconds.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(60000.0), min_length: None, max_length: None } }, provenance: "native:jitter_ms", ..FieldSpec::new("jitter_ms", ScalarType::Integer, "Deterministic HTTP shaping jitter in milliseconds.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: THROUGHPUT_NODE, caveat: "Zero disables throttling; nonzero values must be at least 1024.", provenance: "native:throughput_bytes_per_second", ..FieldSpec::new("throughput_bytes_per_second", ScalarType::Integer, "Browser HTTP shaping throughput in bytes per second.") },
        FieldSpec { default: DefaultValue::Number(0.0), schema: SchemaNode::Scalar { kind: ScalarType::Number, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(100.0), min_length: None, max_length: None } }, provenance: "native:loss_percent", ..FieldSpec::new("loss_percent", ScalarType::Number, "Deterministic browser-HTTP simulated loss percentage.") },
        FieldSpec { default: DefaultValue::Integer(1), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:seed", ..FieldSpec::new("seed", ScalarType::Integer, "Deterministic browser HTTP shaping seed.") },
        FieldSpec { default: DefaultValue::String("rest"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["rest","graphql","json-rpc","raw","grpc-web"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:kind", ..FieldSpec::new("kind", ScalarType::String, "Operation-specific resource or request kind.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:json", ..FieldSpec::new("json", ScalarType::Any, "Arbitrary JSON request body.") },
        FieldSpec { default: DefaultValue::String("same-origin"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["omit","same-origin","include"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:credentials", ..FieldSpec::new("credentials", ScalarType::String, "Fetch credentials policy.") },
        FieldSpec { default: DefaultValue::String("follow"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["follow","error","manual"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:redirect", ..FieldSpec::new("redirect", ScalarType::String, "Fetch redirect policy.") },
        FieldSpec { default: DefaultValue::String("default"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["default","no-store","reload","no-cache","force-cache","only-if-cached"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:cache", ..FieldSpec::new("cache", ScalarType::String, "Fetch cache policy.") },
        FieldSpec { default: DefaultValue::Integer(30000), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(100.0), maximum: Some(120000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") },
        FieldSpec { default: DefaultValue::Integer(1048576), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(8388608.0), min_length: None, max_length: None } }, provenance: "native:max_response_bytes", ..FieldSpec::new("max_response_bytes", ScalarType::Integer, "Maximum HTTP response bytes captured.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:decode_response", ..FieldSpec::new("decode_response", ScalarType::Boolean, "Decode a supported HTTP response body.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:replay_headers", ..FieldSpec::new("replay_headers", ScalarType::Boolean, "Replay retained HTTP request headers.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:replay_body", ..FieldSpec::new("replay_body", ScalarType::Boolean, "Replay the retained HTTP request body.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Requires include_sensitive=true.", provenance: "native:allow_sensitive_headers", ..FieldSpec::new("allow_sensitive_headers", ScalarType::Boolean, "Allow replaying sensitive headers after explicit authorization.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:filter_url", ..FieldSpec::new("filter_url", ScalarType::String, "URL substring used to filter journal records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:filter_method", ..FieldSpec::new("filter_method", ScalarType::String, "HTTP method used to filter journal records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(100.0), maximum: Some(999.0), min_length: None, max_length: None } }, provenance: "native:filter_status", ..FieldSpec::new("filter_status", ScalarType::Integer, "HTTP status used to filter journal records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:filter_event", ..FieldSpec::new("filter_event", ScalarType::String, "Event type used to filter journal records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:frame_context", ..FieldSpec::new("frame_context", ScalarType::String, "Frame browsing-context filter.") },
        FieldSpec { default: DefaultValue::Integer(100), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(512.0), min_length: None, max_length: None } }, provenance: "native:stream_limit", ..FieldSpec::new("stream_limit", ScalarType::Integer, "Maximum retained stream events returned.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:stream_offset", ..FieldSpec::new("stream_offset", ScalarType::Integer, "Zero-based retained stream event offset.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:failed", ..FieldSpec::new("failed", ScalarType::Boolean, "Restrict results to failed records.") }
        ],
        &[
        contract("get", &["request"]),
        contract("export", &["path"]),
        contract("remove-intercept", &["intercept"]),
        contract("continue", &["request"]),
        contract("continue-response", &["request"]),
        contract("respond", &["request"]),
        contract("fail", &["request"]),
        contract("auth", &["request"]),
        contract("http-send", &["url"]),
        contract("http-replay", &["request"]),
        contract("eventsource-inject", &["data"])
        ],
        NETWORK_RULES,
        meta(
            "action=status; start captures bodies=true; get includes bodies=true; sensitive=false",
            "entries<=2048; body/item<=1 MiB; result<=8 MiB; collector<=32 MiB; exports mode 0600",
            "opt-in monitor or explicit browser-channel mutation; stream injection synthetic; shape never packet-level",
            r#"{"action":"status"}"#,
        ),
    ),
    command(
        "console",
        NativeRoute::Console,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["start","status","list","export","clear","stop"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { default: DefaultValue::Integer(512), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(2048.0), min_length: None, max_length: None } }, provenance: "native:max_entries", ..FieldSpec::new("max_entries", ScalarType::Integer, "Maximum retained or returned entries.") },
        FieldSpec { default: DefaultValue::Integer(100), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(512.0), min_length: None, max_length: None } }, provenance: "native:limit", ..FieldSpec::new("limit", ScalarType::Integer, "Maximum records returned by this operation.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:offset", ..FieldSpec::new("offset", ScalarType::Integer, "Zero-based pagination or byte offset.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:errors_only", ..FieldSpec::new("errors_only", ScalarType::Boolean, "Restrict results to failed or error records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:realm", ..FieldSpec::new("realm", ScalarType::String, "WebDriver BiDi realm identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:level", ..FieldSpec::new("level", ScalarType::String, "Console severity level filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:worker_type", ..FieldSpec::new("worker_type", ScalarType::String, "Worker-kind filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:navigation_epoch", ..FieldSpec::new("navigation_epoch", ScalarType::Integer, "Navigation generation used to filter journal records.") },
        ],
        &[
        contract("export", &["path"])
        ],
        meta(
            "action=list; sensitive=false; limit=100",
            "entries<=2048; result<=8 MiB; export mode 0600",
            "opt-in bounded console history",
            r#"{"action":"list"}"#,
        ),
    ),
    command(
        "errors",
        NativeRoute::Console,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","export","clear"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { default: DefaultValue::Integer(512), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(2048.0), min_length: None, max_length: None } }, provenance: "native:max_entries", ..FieldSpec::new("max_entries", ScalarType::Integer, "Maximum retained or returned entries.") },
        FieldSpec { default: DefaultValue::Integer(100), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(512.0), min_length: None, max_length: None } }, provenance: "native:limit", ..FieldSpec::new("limit", ScalarType::Integer, "Maximum records returned by this operation.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:offset", ..FieldSpec::new("offset", ScalarType::Integer, "Zero-based pagination or byte offset.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:errors_only", ..FieldSpec::new("errors_only", ScalarType::Boolean, "Restrict results to failed or error records.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:realm", ..FieldSpec::new("realm", ScalarType::String, "WebDriver BiDi realm identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:level", ..FieldSpec::new("level", ScalarType::String, "Console severity level filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:worker_type", ..FieldSpec::new("worker_type", ScalarType::String, "Worker-kind filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:navigation_epoch", ..FieldSpec::new("navigation_epoch", ScalarType::Integer, "Navigation generation used to filter journal records.") },
        ],
        &[
        contract("export", &["path"])
        ],
        meta(
            "action=list; sensitive=false; limit=100",
            "entries<=2048; result<=8 MiB; export mode 0600",
            "bounded error history",
            r#"{"action":"list"}"#,
        ),
    ),
    command(
        "download",
        NativeRoute::Download,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["start","status","list","wait","get","clear","stop","deny","cancel"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:navigation", ..FieldSpec::new("navigation", ScalarType::String, "Managed navigation identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:download", ..FieldSpec::new("download", ScalarType::String, "Managed download identifier.") },
        FieldSpec { default: DefaultValue::Integer(30000), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(120000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:remove_partial_data", ..FieldSpec::new("remove_partial_data", ScalarType::Boolean, "Delete a canceled download partial file.") }
        ],
        &[
        contract("start", &["path"]),
        contract("get", &["navigation"]),
        contract("cancel", &["download"])
        ],
        meta(
            "action=list; paths redacted",
            "managed entries bounded; files mode 0600; private directory required for start",
            "download lifecycle mutation/read",
            r#"{"action":"list"}"#,
        ),
    ),
    command(
        "downloads",
        NativeRoute::Download,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["start","status","list","wait","get","clear","stop","deny","cancel"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:navigation", ..FieldSpec::new("navigation", ScalarType::String, "Managed navigation identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:download", ..FieldSpec::new("download", ScalarType::String, "Managed download identifier.") },
        FieldSpec { default: DefaultValue::Integer(30000), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(120000.0), min_length: None, max_length: None } }, provenance: "native:timeout_ms", ..FieldSpec::new("timeout_ms", ScalarType::Integer, "Operation timeout in milliseconds.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:remove_partial_data", ..FieldSpec::new("remove_partial_data", ScalarType::Boolean, "Delete a canceled download partial file.") }
        ],
        &[
        contract("start", &["path"]),
        contract("get", &["navigation"]),
        contract("cancel", &["download"])
        ],
        meta(
            "alias of download; action=list",
            "managed entries bounded; files mode 0600; private directory required for start",
            "download lifecycle mutation/read",
            r#"{"action":"list"}"#,
        ),
    ),
    command(
        "clipboard",
        NativeRoute::Clipboard,
        &[
        FieldSpec { default: DefaultValue::String("read"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["read","write","clear"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { required_when: RequiredWhen::Equals("action", "write"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(1048576) } }, caveat: "Sensitive clipboard text.", provenance: "native:value", ..FieldSpec::new("value", ScalarType::String, "Operation-specific JSON value.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") }
        ],
        &[
        contract("write", &["value"])
        ],
        meta(
            "action=read; sensitive=false",
            "clipboard text<=1 MiB",
            "sensitive clipboard state read/mutation",
            r#"{"action":"read"}"#,
        ),
    ),
    command(
        "permissions",
        NativeRoute::Permissions,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","set","reset","reset-all"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Operation-specific resource name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["granted","denied","prompt"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:state", ..FieldSpec::new("state", ScalarType::String, "Permission state.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:origin", ..FieldSpec::new("origin", ScalarType::String, "Explicit HTTP(S) origin; defaults to current page.") }
        ],
        &[
        contract("set", &["name","state"]),
        contract("reset", &["name"])
        ],
        meta(
            "action=list; origin=current page",
            "permission inventory browser-bounded",
            "standard BiDi permission state read/mutation",
            r#"{"action":"list"}"#,
        ),
    ),
    command(
        "browsing-data",
        NativeRoute::BrowsingData,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:origin", ..FieldSpec::new("origin", ScalarType::String, "Explicit HTTP or HTTPS origin.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(16) }, provenance: "native:types", ..FieldSpec::new("types", ScalarType::Any, "Browsing-data categories selected for clearing.") },
        FieldSpec { default: DefaultValue::String("clear"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["clear"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") }
        ],
        &[

        ],
        meta(
            "action=clear",
            "types=1..16 strings; request<=1,000,000 bytes",
            "destructive origin-scoped browser-data mutation",
            r#"{"action":"clear","origin":"https://example.test","types":["cookies"]}"#,
        ),
    ),
    command(
        "inspect",
        NativeRoute::Inspect,
        &[
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:all_frames", ..FieldSpec::new("all_frames", ScalarType::Boolean, "Apply the operation to all frames in the active tab.") },
        FieldSpec { default: DefaultValue::Integer(500), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(2000.0), min_length: None, max_length: None } }, provenance: "native:max_nodes", ..FieldSpec::new("max_nodes", ScalarType::Integer, "Maximum deep DOM nodes returned on this page.") },
        FieldSpec { default: DefaultValue::Integer(16), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(32.0), min_length: None, max_length: None } }, provenance: "native:depth", ..FieldSpec::new("depth", ScalarType::Integer, "Maximum serialized DOM graph depth.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:continuation", ..FieldSpec::new("continuation", ScalarType::String, "Opaque continuation token tied to navigation state.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") }
        ],
        &[

        ],
        meta(
            "selected frame; sensitive=false",
            "nodes<=2000; output<=8 MiB",
            "read-only deep DOM/shadow/UA/accessibility/CSS graph",
            r#"{"max_nodes":100,"depth":4}"#,
        ),
    ),
    command_with_rules(
        "dom",
        NativeRoute::Dom,
        &[
        FieldSpec { default: DefaultValue::String("get"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["get","query","follow","set-attribute","remove-attribute","set-text","set-html","set-value","set-property","set-style","class","insert","move","clone","replace","adopt-style","call","dispatch","remove"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:target", ..FieldSpec::new("target", ScalarType::String, "Selector, retained reference, context, or tab target.") },
        FieldSpec { default: DefaultValue::String("text"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:property", ..FieldSpec::new("property", ScalarType::String, "DOM property selected for reading or mutation.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:selector", ..FieldSpec::new("selector", ScalarType::String, "CSS selector or retained element reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["parent","host","shadow","slot","assigned","labelled-by","described-by","controls","owns"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:relation", ..FieldSpec::new("relation", ScalarType::String, "DOM relationship traversal mode.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: Some(127.0), min_length: None, max_length: None } }, provenance: "native:index", ..FieldSpec::new("index", ScalarType::Integer, "Zero-based bounded item index.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Operation-specific resource name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:value", ..FieldSpec::new("value", ScalarType::Any, "Operation-specific JSON value.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(1048576) } }, provenance: "native:html", ..FieldSpec::new("html", ScalarType::String, "Bounded HTML markup string.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: Some(1048576) } }, provenance: "native:css", ..FieldSpec::new("css", ScalarType::String, "Bounded CSS source string.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["add","remove","toggle"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:operation", ..FieldSpec::new("operation", ScalarType::String, "Operation-specific mutation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["beforebegin","afterbegin","beforeend","afterend","append","prepend","before","after"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:position", ..FieldSpec::new("position", ScalarType::String, "DOM insertion or destination position.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:destination", ..FieldSpec::new("destination", ScalarType::String, "Destination selector or retained reference.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:source", ..FieldSpec::new("source", ScalarType::String, "Operation-specific source identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:method", ..FieldSpec::new("method", ScalarType::String, "Operation or HTTP method name.") },
        FieldSpec { schema: SchemaNode::Array { items: &ANY_NODE, min_items: None, max_items: Some(256) }, provenance: "native:args", ..FieldSpec::new("args", ScalarType::Any, "Bounded arbitrary JSON argument list.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:event", ..FieldSpec::new("event", ScalarType::String, "Synthetic event type or journal event filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:detail", ..FieldSpec::new("detail", ScalarType::Any, "Arbitrary JSON CustomEvent detail.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") }
        ],
        &[
        contract("query", &["selector"]),
        contract("follow", &["relation"]),
        contract("set-attribute", &["name","value"]),
        contract("remove-attribute", &["name"]),
        contract("set-text", &["value"]),
        contract("set-html", &["html"]),
        contract("set-value", &["value"]),
        contract("set-property", &["name"]),
        contract("set-style", &["name","value"]),
        contract("class", &["operation","name"]),
        contract("insert", &["html"]),
        contract("move", &["destination"]),
        contract("clone", &["destination"]),
        contract("adopt-style", &["css"]),
        contract("call", &["method"]),
        contract("dispatch", &["event"])
        ],
        DOM_RULES,
        meta(
            "get property=text; call args=[]",
            "input<=1 MiB; output<=8 MiB; refs bounded/context-local",
            "direct DOM read/mutation; dispatched events are synthetic, never trusted input",
            r#"{"action":"get","target":"body"}"#,
        ),
    ),
    command(
        "runtime",
        NativeRoute::Runtime,
        &[
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","evaluate","call","disown"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:realm", ..FieldSpec::new("realm", ScalarType::String, "WebDriver BiDi realm identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:type", ..FieldSpec::new("type", ScalarType::String, "Realm, worker, or resource type filter.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(2097152) } }, provenance: "native:expression", ..FieldSpec::new("expression", ScalarType::String, "Bounded JavaScript expression.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(2097152) } }, provenance: "native:function", ..FieldSpec::new("function", ScalarType::String, "Bounded JavaScript function declaration.") },
        FieldSpec { schema: SchemaNode::Array { items: &ANY_NODE, min_items: None, max_items: Some(256) }, provenance: "native:args", ..FieldSpec::new("args", ScalarType::Any, "Bounded arbitrary JSON argument list.") },
        FieldSpec { schema: SchemaNode::Array { items: &STRING_NODE, min_items: Some(1), max_items: Some(256) }, provenance: "native:handles", ..FieldSpec::new("handles", ScalarType::Any, "Remote object handles to disown.") },
        FieldSpec { default: DefaultValue::String("none"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["none","root"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:ownership", ..FieldSpec::new("ownership", ScalarType::String, "WebDriver BiDi result ownership mode.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:await_promise", ..FieldSpec::new("await_promise", ScalarType::Boolean, "Await promise settlement before returning.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") },
        FieldSpec { default: DefaultValue::Integer(256), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(512.0), min_length: None, max_length: None } }, provenance: "native:limit", ..FieldSpec::new("limit", ScalarType::Integer, "Maximum realms returned by this operation.") }
        ],
        &[
        contract("evaluate", &["expression"]),
        contract("call", &["function"]),
        contract("disown", &["handles"])
        ],
        meta(
            "action=list; await_promise=true; ownership=none; limit=256",
            "input<=2 MiB; output<=8 MiB; args<=256; handles bounded/context-local",
            "native window/all-worker realm execution",
            r#"{"action":"list"}"#,
        ),
    ),
    command_with_rules(
        "debug",
        NativeRoute::Debug,
        &[
        FieldSpec { default: DefaultValue::String("status"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["status","start","sources","source","search","coverage","breakpoints","breakpoint-add","breakpoint-remove","pause","paused","resume","step","step-over","step-in","step-out","frames","scopes","evaluate","execute","set-variable","watch","heap-snapshot","heap-census","heap-dominator","heap-object","heap-retaining-paths","heap-read","heap-export","heap-delete","stop"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:action", ..FieldSpec::new("action", ScalarType::String, "Operation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:context", ..FieldSpec::new("context", ScalarType::String, "Browsing context ID within the active tab.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:source", ..FieldSpec::new("source", ScalarType::String, "Operation-specific source identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(4096) } }, provenance: "native:query", ..FieldSpec::new("query", ScalarType::String, "Bounded search query text.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:breakpoint", ..FieldSpec::new("breakpoint", ScalarType::String, "Forensic breakpoint identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:heap", ..FieldSpec::new("heap", ScalarType::String, "Forensic heap snapshot handle.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: Some(1048576) } }, provenance: "native:expression", ..FieldSpec::new("expression", ScalarType::String, "Bounded JavaScript expression.") },
        FieldSpec { default: DefaultValue::String("list"), schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["list","add","remove"], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:operation", ..FieldSpec::new("operation", ScalarType::String, "Operation-specific mutation discriminator.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:watch", ..FieldSpec::new("watch", ScalarType::String, "Forensic watch-expression identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, provenance: "native:name", ..FieldSpec::new("name", ScalarType::String, "Operation-specific resource name.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Any, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:value", ..FieldSpec::new("value", ScalarType::Any, "Operation-specific JSON value.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:line", ..FieldSpec::new("line", ScalarType::Integer, "One-based source line number.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:column", ..FieldSpec::new("column", ScalarType::Integer, "Zero-based source column number.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:scope", ..FieldSpec::new("scope", ScalarType::Integer, "Service-worker or forensic scope identifier.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:node", ..FieldSpec::new("node", ScalarType::Integer, "Heap graph node identifier.") },
        FieldSpec { default: DefaultValue::Integer(0), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(0.0), maximum: None, min_length: None, max_length: None } }, provenance: "native:offset", ..FieldSpec::new("offset", ScalarType::Integer, "Zero-based pagination or byte offset.") },
        FieldSpec { default: DefaultValue::Integer(100), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(10000.0), min_length: None, max_length: None } }, provenance: "native:limit", ..FieldSpec::new("limit", ScalarType::Integer, "Maximum records returned by this operation.") },
        FieldSpec { default: DefaultValue::Integer(268435456), schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1048576.0), maximum: Some(1073741824.0), min_length: None, max_length: None } }, provenance: "native:maxBytes", ..FieldSpec::new("maxBytes", ScalarType::Integer, "Maximum bytes accepted or returned.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::Integer, enum_values: &[], bounds: Bounds { minimum: Some(1.0), maximum: Some(1073741824.0), min_length: None, max_length: None } }, caveat: "Compatibility alias; maxBytes is the wire field.", provenance: "native:max_bytes", ..FieldSpec::new("max_bytes", ScalarType::Integer, "Maximum bytes accepted or returned.") },
        FieldSpec { schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(1), max_length: None } }, caveat: "Paths and file contents may be sensitive.", provenance: "native:path", ..FieldSpec::new("path", ScalarType::String, "Local output or managed-resource path.") },
        FieldSpec { default: DefaultValue::Boolean(true), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, provenance: "native:await_promise", ..FieldSpec::new("await_promise", ScalarType::Boolean, "Await promise settlement before returning.") },
        FieldSpec { default: DefaultValue::Boolean(false), schema: SchemaNode::Scalar { kind: ScalarType::Boolean, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: None, max_length: None } }, caveat: "Explicit sensitive-data access.", provenance: "native:include_sensitive", ..FieldSpec::new("include_sensitive", ScalarType::Boolean, "Return otherwise redacted sensitive values.") }
        ],
        &[
        contract("source", &["source"]),
        contract("search", &["query"]),
        contract("breakpoint-add", &["source","line"]),
        contract("breakpoint-remove", &["breakpoint"]),
        contract("evaluate", &["expression"]),
        contract("execute", &["expression"]),
        contract("set-variable", &["scope","name","value"]),
        contract("heap-census", &["heap"]),
        contract("heap-dominator", &["heap"]),
        contract("heap-object", &["heap","node"]),
        contract("heap-retaining-paths", &["heap","node"]),
        contract("heap-read", &["heap"]),
        contract("heap-export", &["heap","path"]),
        contract("heap-delete", &["heap"])
        ],
        DEBUG_RULES,
        meta(
            "action=status; AGENTFOX_DEBUG_ACCESS=1 for attachment; workerDebugging=false",
            "one window; breakpoints<=1024; watches<=64; output<=2 MiB; heaps<=8/1 GiB; files mode 0600",
            "explicit scoped forensic Debugger attachment; normal mode remains debugger-free",
            r#"{"action":"status"}"#,
        ),
    ),
    command(
        "debuggee-status",
        NativeRoute::DebuggeeStatus,
        &[

        ],
        &[

        ],
        meta(
            "selected session",
            "all reachable parent/content runtimes and registered workers",
            "read-only native diagnostic; diagnosticCreatesDebugger=false",
            r#"{}"#,
        ),
    ),
    command(
        "raw-bidi",
        NativeRoute::RawBidi,
        &[
        FieldSpec { required_when: RequiredWhen::Always, schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { minimum: None, maximum: None, min_length: Some(3), max_length: None } }, caveat: "Raw privileged escape hatch.", provenance: "native:method", ..FieldSpec::new("method", ScalarType::String, "BiDi module.command method name.") },
        FieldSpec { default: DefaultValue::Object, schema: ARBITRARY_PARAMS_NODE, caveat: "Raw privileged escape hatch.", provenance: "native:params", ..FieldSpec::new("params", ScalarType::Any, "Raw BiDi params object.") }
        ],
        &[

        ],
        meta(
            "params={}",
            "frame<=64 MiB; checked unsigned response ID",
            "raw privileged BiDi escape hatch",
            r#"{"method":"session.status","params":{}}"#,
        ),
    )
];
