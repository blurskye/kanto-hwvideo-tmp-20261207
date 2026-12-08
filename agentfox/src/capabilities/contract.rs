use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScalarType {
    Any,
    String,
    Boolean,
    Integer,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DefaultValue {
    None,
    String(&'static str),
    Boolean(bool),
    Integer(i64),
    Number(f64),
    Object,
    ArrayString(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug)]
struct FieldDefaultConstraint {
    field: &'static str,
    value: DefaultValue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RequiredWhen {
    Never,
    Always,
    Equals(&'static str, &'static str),
    In(&'static str, &'static [&'static str]),
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    minimum: Option<f64>,
    maximum: Option<f64>,
    min_length: Option<usize>,
    max_length: Option<usize>,
}

const NO_BOUNDS: Bounds = Bounds {
    minimum: None,
    maximum: None,
    min_length: None,
    max_length: None,
};
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const MIN_SAFE_INTEGER: f64 = -9_007_199_254_740_991.0;

pub(crate) fn json_i64(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        let value = value.as_f64()?;
        (value.is_finite()
            && value.fract() == 0.0
            && value >= i64::MIN as f64
            && value < -(i64::MIN as f64))
            .then_some(value as i64)
    })
}

pub(crate) fn json_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let value = value.as_f64()?;
        (value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value < u64::MAX as f64)
            .then_some(value as u64)
    })
}

#[derive(Clone, Copy, Debug)]
enum AdditionalProperties {
    Deny,
    Typed(&'static SchemaNode),
    Arbitrary,
}

#[derive(Clone, Copy, Debug)]
struct ObjectSpec {
    properties: &'static [FieldSpec],
    additional: AdditionalProperties,
    min_properties: Option<usize>,
    max_properties: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
enum SchemaNode {
    AccountName,
    LaunchOptions,
    Scalar {
        kind: ScalarType,
        enum_values: &'static [&'static str],
        bounds: Bounds,
    },
    Array {
        items: &'static SchemaNode,
        min_items: Option<usize>,
        max_items: Option<usize>,
    },
    Object(ObjectSpec),
    OneOf(&'static [SchemaNode]),
}

const ANY_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::Any,
    enum_values: &[],
    bounds: NO_BOUNDS,
};
const STRING_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &[],
    bounds: NO_BOUNDS,
};
const ZERO_INTEGER_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::Integer,
    enum_values: &[],
    bounds: Bounds {
        minimum: Some(0.0),
        maximum: Some(0.0),
        ..NO_BOUNDS
    },
};
const THROUGHPUT_INTEGER_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::Integer,
    enum_values: &[],
    bounds: Bounds {
        minimum: Some(1024.0),
        maximum: Some(1_000_000_000.0),
        ..NO_BOUNDS
    },
};
const THROUGHPUT_NODES: &[SchemaNode] = &[ZERO_INTEGER_NODE, THROUGHPUT_INTEGER_NODE];
const THROUGHPUT_NODE: SchemaNode = SchemaNode::OneOf(THROUGHPUT_NODES);
const URL_PATTERN_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &["pattern", "string"],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.type",
        ..FieldSpec::new(
            "type",
            ScalarType::String,
            "WebDriver BiDi URL-pattern representation.",
        )
    },
    FieldSpec {
        required_when: RequiredWhen::Equals("type", "string"),
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: Bounds {
                min_length: Some(1),
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:network.addIntercept.urlPatterns.pattern",
        ..FieldSpec::new("pattern", ScalarType::String, "String URL pattern.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &["file", "http", "https", "ws", "wss"],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.protocol",
        ..FieldSpec::new(
            "protocol",
            ScalarType::String,
            "Structured URL-pattern protocol.",
        )
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.hostname",
        ..FieldSpec::new(
            "hostname",
            ScalarType::String,
            "Structured URL-pattern hostname.",
        )
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.port",
        ..FieldSpec::new("port", ScalarType::String, "Structured URL-pattern port.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.pathname",
        ..FieldSpec::new(
            "pathname",
            ScalarType::String,
            "Structured URL-pattern pathname.",
        )
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.addIntercept.urlPatterns.search",
        ..FieldSpec::new(
            "search",
            ScalarType::String,
            "Structured URL-pattern query.",
        )
    },
];
const URL_PATTERN_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: URL_PATTERN_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: Some(1),
    max_properties: Some(7),
});

const BYTES_VALUE_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &["string", "base64"],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:network.BytesValue.type",
        ..FieldSpec::new("type", ScalarType::String, "WebDriver BiDi byte encoding.")
    },
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: Bounds {
                max_length: Some(2_097_152),
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:network.BytesValue.value",
        ..FieldSpec::new("value", ScalarType::String, "Encoded byte value.")
    },
];
const BYTES_VALUE_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: BYTES_VALUE_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: Some(2),
    max_properties: Some(2),
});
const TEXT_OR_BYTES_VALUE_NODES: &[SchemaNode] = &[STRING_NODE, BYTES_VALUE_NODE];
const TEXT_OR_BYTES_VALUE_NODE: SchemaNode = SchemaNode::OneOf(TEXT_OR_BYTES_VALUE_NODES);

const INTERCEPT_PHASE_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &["authRequired", "beforeRequestSent", "responseStarted"],
    bounds: NO_BOUNDS,
};

const STRING_OR_INTEGER_NODES: &[SchemaNode] = &[
    STRING_NODE,
    SchemaNode::Scalar {
        kind: ScalarType::Integer,
        enum_values: &[],
        bounds: Bounds {
            minimum: Some(0.0),
            maximum: None,
            ..NO_BOUNDS
        },
    },
];
const STRING_OR_INTEGER_NODE: SchemaNode = SchemaNode::OneOf(STRING_OR_INTEGER_NODES);

const HEADLESS_NODES: &[SchemaNode] = &[
    SchemaNode::Scalar {
        kind: ScalarType::Boolean,
        enum_values: &[],
        bounds: NO_BOUNDS,
    },
    SchemaNode::Scalar {
        kind: ScalarType::String,
        enum_values: &["virtual"],
        bounds: NO_BOUNDS,
    },
];
const HEADLESS_NODE: SchemaNode = SchemaNode::OneOf(HEADLESS_NODES);
const ACCOUNT_NAME_PATTERN: &str = r"^(?!\.{1,2}$)[^/\\\x00-\x1f\x7f-\x9f]{1,128}(?![\s\S])";

pub(crate) fn validate_account_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.chars().count() > 128
        || matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err("account name must contain 1..128 characters, without control characters or path separators, and cannot be '.' or '..'".into());
    }
    Ok(())
}

const ADBLOCK_LEVEL_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &["off", "standard", "aggressive"],
    bounds: NO_BOUNDS,
};
const LAUNCH_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        schema: ADBLOCK_LEVEL_NODE,
        provenance: "native:launch_options.adblock",
        ..FieldSpec::new("adblock", ScalarType::String, "AgentFox Shields level; defaults off. For a named account, an explicit value updates its retained default.")
    },
    FieldSpec {
        schema: SchemaNode::AccountName,
        provenance: "native:launch_options.account",
        ..FieldSpec::new("account", ScalarType::String, "Named persistent account, scoped to the authenticated owner. Mutually exclusive with user_data_dir.")
    },
    FieldSpec {
        required_when: RequiredWhen::Never,
        provenance: "native:launch_options.user_data_dir",
        schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &[], bounds: Bounds { min_length: Some(1), ..NO_BOUNDS } },
        ..FieldSpec::new(
            "user_data_dir",
            ScalarType::String,
            "Persistent profile directory.",
        )
    },
    FieldSpec {
        required_when: RequiredWhen::Never,
        schema: HEADLESS_NODE,
        provenance: "native:launch_options.headless",
        ..FieldSpec::new(
            "headless",
            ScalarType::Any,
            "Per-session render mode: true is native headless, false is headed, and virtual is the hidden GPU capsule.",
        )
    },
    FieldSpec {
        required_when: RequiredWhen::Never,
        provenance: "firefox:dom.push.connection.enabled",
        ..FieldSpec::new(
            "web_push",
            ScalarType::Boolean,
            "Enable AgentFox Web Push connections for this browser session.",
        )
    },
    FieldSpec {
        required_when: RequiredWhen::Never,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &["pipe", "websocket"],
            bounds: NO_BOUNDS,
        },
        provenance: "engine:transport",
        ..FieldSpec::new(
            "engine_transport",
            ScalarType::String,
            "AgentFox BiDi transport. Pipe is the zero-listener default; websocket enables loopback interoperability.",
        )
    },
    FieldSpec {
        required_when: RequiredWhen::Never,
        schema: SchemaNode::Scalar {
            kind: ScalarType::Integer,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: Some(65_535.0),
                ..NO_BOUNDS
            },
        },
        provenance: "firefox:remote-debugging-port",
        ..FieldSpec::new(
            "bidi_port",
            ScalarType::Integer,
            "Loopback WebDriver BiDi port in websocket mode; zero selects an ephemeral port.",
        )
    },
    FieldSpec {
        provenance: "native:launch_options.proxy",
        ..FieldSpec::new("proxy", ScalarType::String, "HTTP(S) or SOCKS5(H) proxy URL with optional authentication, or direct to clear a saved transport.")
    },
    FieldSpec {
        provenance: "native:launch_options.vpn",
        ..FieldSpec::new("vpn", ScalarType::String, "Trusted-local wireguard:/path.conf or openvpn:/path.ovpn; mutually exclusive with proxy.")
    },
    FieldSpec {
        provenance: "native:launch_options.timezone",
        ..FieldSpec::new("timezone", ScalarType::String, "IANA timezone for the browser process.")
    },
    FieldSpec {
        provenance: "native:launch_options.locale",
        ..FieldSpec::new("locale", ScalarType::String, "Requested Firefox locale (language tag).")
    },
    FieldSpec {
        provenance: "native:launch_options.accept_languages",
        ..FieldSpec::new("accept_languages", ScalarType::String, "Comma-separated preferred language tags.")
    },
    FieldSpec {
        provenance: "native:launch_options.geo_consistency",
        schema: SchemaNode::Scalar { kind: ScalarType::String, enum_values: &["auto", "off"], bounds: NO_BOUNDS },
        ..FieldSpec::new("geo_consistency", ScalarType::String, "Opt-in exit-IP geolocation; reports why it was skipped if unavailable.")
    },
    FieldSpec {
        provenance: "native:launch_options.use_account_network",
        ..FieldSpec::new("use_account_network", ScalarType::Boolean, "Require and use the selected account's stored proxy or VPN without transmitting credentials.")
    },
    FieldSpec {
        provenance: "native:launch_options.persist_network",
        ..FieldSpec::new("persist_network", ScalarType::Boolean, "Save the effective network and locale settings for the selected account.")
    },
];
const LAUNCH_NODE: SchemaNode = SchemaNode::LaunchOptions;
const LAUNCH_OBJECT_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: LAUNCH_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: None,
    max_properties: Some(LAUNCH_PROPERTIES.len()),
});
const EMPTY_OBJECT_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: &[],
    additional: AdditionalProperties::Deny,
    min_properties: None,
    max_properties: Some(0),
});
const OPEN_OBSERVE_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        provenance: "native:open.observe.network",
        ..FieldSpec::new(
            "network",
            ScalarType::Boolean,
            "Capture network traffic before navigation.",
        )
    },
    FieldSpec {
        provenance: "native:open.observe.console",
        ..FieldSpec::new(
            "console",
            ScalarType::Boolean,
            "Capture console output before navigation.",
        )
    },
    FieldSpec {
        provenance: "native:open.observe.errors",
        ..FieldSpec::new(
            "errors",
            ScalarType::Boolean,
            "Capture script errors before navigation.",
        )
    },
];
const OPEN_OBSERVE_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: OPEN_OBSERVE_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: Some(1),
    max_properties: Some(3),
});
const OPEN_RETURN_PROPERTIES: &[FieldSpec] = &[FieldSpec {
    schema: SchemaNode::Scalar {
        kind: ScalarType::String,
        enum_values: &["interactive", "full"],
        bounds: NO_BOUNDS,
    },
    provenance: "native:open.return.snapshot",
    ..FieldSpec::new(
        "snapshot",
        ScalarType::String,
        "Return a first page snapshot after navigation.",
    )
}];
const OPEN_RETURN_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: OPEN_RETURN_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: Some(1),
    max_properties: Some(1),
});
const COOKIE_IMPORT_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: Bounds {
                min_length: Some(1),
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:storage.setCookie.domain",
        ..FieldSpec::new("domain", ScalarType::String, "Cookie domain.")
    },
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:storage.setCookie.name",
        ..FieldSpec::new("name", ScalarType::String, "Cookie name.")
    },
    FieldSpec {
        required_when: RequiredWhen::Always,
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        caveat: "Sensitive cookie value.",
        provenance: "bidi:storage.setCookie.value",
        ..FieldSpec::new("value", ScalarType::String, "Cookie value.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:storage.setCookie.path",
        ..FieldSpec::new("path", ScalarType::String, "Cookie path.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Boolean,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:storage.setCookie.secure",
        ..FieldSpec::new("secure", ScalarType::Boolean, "Secure cookie flag.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Boolean,
            enum_values: &[],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:storage.setCookie.httpOnly",
        ..FieldSpec::new("httpOnly", ScalarType::Boolean, "HTTP-only cookie flag.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Integer,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(1.0),
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:storage.setCookie.expiry",
        ..FieldSpec::new(
            "expiry",
            ScalarType::Integer,
            "Positive expiry timestamp in seconds.",
        )
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values: &["strict", "lax", "none", "default"],
            bounds: NO_BOUNDS,
        },
        provenance: "bidi:storage.setCookie.sameSite",
        ..FieldSpec::new("sameSite", ScalarType::String, "Cookie SameSite mode.")
    },
];
const COOKIE_IMPORT_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: COOKIE_IMPORT_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: Some(3),
    max_properties: Some(8),
});

const MARGIN_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.margin.top",
        ..FieldSpec::new("top", ScalarType::Number, "Top margin in centimeters.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.margin.bottom",
        ..FieldSpec::new(
            "bottom",
            ScalarType::Number,
            "Bottom margin in centimeters.",
        )
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.margin.left",
        ..FieldSpec::new("left", ScalarType::Number, "Left margin in centimeters.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.margin.right",
        ..FieldSpec::new("right", ScalarType::Number, "Right margin in centimeters.")
    },
];
const MARGIN_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: MARGIN_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: None,
    max_properties: Some(4),
});
const PAGE_PROPERTIES: &[FieldSpec] = &[
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.page.width",
        ..FieldSpec::new("width", ScalarType::Number, "Paper width in centimeters.")
    },
    FieldSpec {
        schema: SchemaNode::Scalar {
            kind: ScalarType::Number,
            enum_values: &[],
            bounds: Bounds {
                minimum: Some(0.0),
                maximum: None,
                ..NO_BOUNDS
            },
        },
        provenance: "bidi:browsingContext.print.page.height",
        ..FieldSpec::new("height", ScalarType::Number, "Paper height in centimeters.")
    },
];
const PAGE_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: PAGE_PROPERTIES,
    additional: AdditionalProperties::Deny,
    min_properties: None,
    max_properties: Some(2),
});
const STRING_MAP_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: &[],
    additional: AdditionalProperties::Typed(&STRING_NODE),
    min_properties: None,
    max_properties: Some(256),
});
const HTTP_HEADER_VALUE_NODE: SchemaNode = SchemaNode::Scalar {
    kind: ScalarType::String,
    enum_values: &[],
    bounds: Bounds {
        max_length: Some(65536),
        ..NO_BOUNDS
    },
};
const HTTP_HEADER_MAP_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: &[],
    additional: AdditionalProperties::Typed(&HTTP_HEADER_VALUE_NODE),
    min_properties: None,
    max_properties: Some(128),
});
const ARBITRARY_PARAMS_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: &[],
    additional: AdditionalProperties::Arbitrary,
    min_properties: None,
    max_properties: None,
});

#[derive(Clone, Copy, Debug)]
struct FieldSpec {
    name: &'static str,
    schema: SchemaNode,
    required_when: RequiredWhen,
    default: DefaultValue,
    description: &'static str,
    caveat: &'static str,
    provenance: &'static str,
}

impl FieldSpec {
    const fn new(name: &'static str, kind: ScalarType, description: &'static str) -> Self {
        Self {
            name,
            schema: SchemaNode::Scalar {
                kind,
                enum_values: &[],
                bounds: NO_BOUNDS,
            },
            required_when: RequiredWhen::Never,
            default: DefaultValue::None,
            description,
            caveat: "No additional caveat.",
            provenance: "native:canonical",
        }
    }
}
#[derive(Clone, Copy)]
struct CommandHelp {
    name: &'static str,
    action: &'static str,
    summary: &'static str,
    usage: &'static str,
    arguments: &'static str,
    defaults: &'static str,
    bounds: &'static str,
    classification: &'static str,
    example: &'static str,
}
#[derive(Clone, Copy)]
struct ActionHelp {
    family: &'static str,
    action: &'static str,
    summary: &'static str,
    usage: &'static str,
    arguments: &'static str,
    defaults: &'static str,
    bounds: &'static str,
    classification: &'static str,
    example: &'static str,
}

#[derive(Clone, Copy, Debug)]
struct ActionContract {
    action: &'static str,
    required: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
struct FieldValueCondition {
    field: &'static str,
    value: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FieldCardinality {
    None,
    AtLeastOne(&'static [&'static str]),
    ExactlyOne(&'static [&'static str]),
    AtMostOne(&'static [&'static str]),
}

impl FieldCardinality {
    const fn fields(self) -> &'static [&'static str] {
        match self {
            Self::None => &[],
            Self::AtLeastOne(fields) | Self::ExactlyOne(fields) | Self::AtMostOne(fields) => fields,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct FieldSchemaConstraint {
    field: &'static str,
    schema: &'static SchemaNode,
}

#[derive(Clone, Copy, Debug)]
struct PayloadRule {
    when: &'static [FieldValueCondition],
    require: &'static [&'static str],
    cardinality: FieldCardinality,
    field_schemas: &'static [FieldSchemaConstraint],
    defaults: &'static [FieldDefaultConstraint],
    forbid: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
struct NativeCommandSpec {
    name: &'static str,
    route: NativeRoute,
    fields: &'static [FieldSpec],
    contracts: &'static [ActionContract],
    rules: &'static [PayloadRule],
    defaults: &'static str,
    bounds: &'static str,
    classification: &'static str,
    example: &'static str,
}

const fn contract(action: &'static str, required: &'static [&'static str]) -> ActionContract {
    ActionContract { action, required }
}

const fn condition(field: &'static str, value: &'static str) -> FieldValueCondition {
    FieldValueCondition { field, value }
}

const fn rule(
    when: &'static [FieldValueCondition],
    require: &'static [&'static str],
    cardinality: FieldCardinality,
    forbid: &'static [&'static str],
) -> PayloadRule {
    PayloadRule {
        when,
        require,
        cardinality,
        field_schemas: &[],
        defaults: &[],
        forbid,
    }
}

const fn schema_rule(
    when: &'static [FieldValueCondition],
    field_schemas: &'static [FieldSchemaConstraint],
) -> PayloadRule {
    PayloadRule {
        when,
        require: &[],
        cardinality: FieldCardinality::None,
        field_schemas,
        defaults: &[],
        forbid: &[],
    }
}

const fn at_least_one_rule(
    when: &'static [FieldValueCondition],
    fields: &'static [&'static str],
) -> PayloadRule {
    rule(when, &[], FieldCardinality::AtLeastOne(fields), &[])
}

const fn exactly_one_rule(
    when: &'static [FieldValueCondition],
    fields: &'static [&'static str],
) -> PayloadRule {
    rule(when, &[], FieldCardinality::ExactlyOne(fields), &[])
}

const fn at_most_one_rule(
    when: &'static [FieldValueCondition],
    fields: &'static [&'static str],
) -> PayloadRule {
    rule(when, &[], FieldCardinality::AtMostOne(fields), &[])
}

const fn forbid_rule(
    when: &'static [FieldValueCondition],
    fields: &'static [&'static str],
) -> PayloadRule {
    rule(when, &[], FieldCardinality::None, fields)
}

const fn default_rule(
    when: &'static [FieldValueCondition],
    defaults: &'static [FieldDefaultConstraint],
) -> PayloadRule {
    PayloadRule {
        when,
        require: &[],
        cardinality: FieldCardinality::None,
        field_schemas: &[],
        defaults,
        forbid: &[],
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NativeRoute {
    Session,
    SessionLifecycle,
    Identity,
    Events,
    TabResource,
    Navigation,
    Snapshot,
    Read,
    Get,
    Evaluate,
    Element,
    Keyboard,
    Drag,
    Scroll,
    Mouse,
    Wait,
    Find,
    Screenshot,
    PackedCapture,
    Pdf,
    Set,
    Tabs,
    Frame,
    Dialog,
    Cookies,
    Storage,
    Network,
    Console,
    Download,
    Clipboard,
    Permissions,
    BrowsingData,
    Inspect,
    Dom,
    Runtime,
    Debug,
    DebuggeeStatus,
    RawBidi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeDispatchPlan {
    Route(NativeRoute),
    Navigation(&'static str),
    Element(&'static str),
    Keyboard(&'static str),
    Tab(&'static str),
    Console(&'static str),
    Download(&'static str),
}

pub fn native_dispatch_plan(command: &str, route: NativeRoute) -> Option<NativeDispatchPlan> {
    Some(match route {
        NativeRoute::Navigation => NativeDispatchPlan::Navigation(match command {
            "back" => "back",
            "forward" => "forward",
            "reload" => "reload",
            _ => return None,
        }),
        NativeRoute::Element => NativeDispatchPlan::Element(match command {
            "click" => "click",
            "dblclick" => "dblclick",
            "hover" => "hover",
            "focus" => "focus",
            "fill" => "fill",
            "type" => "type",
            "select" => "select",
            "check" => "check",
            "uncheck" => "uncheck",
            "scrollintoview" => "scrollintoview",
            "upload" => "upload",
            _ => return None,
        }),
        NativeRoute::Keyboard => NativeDispatchPlan::Keyboard(match command {
            "press" => "press",
            "key" => "key",
            "keydown" => "keydown",
            "keyup" => "keyup",
            "keyboard" => "keyboard",
            _ => return None,
        }),
        NativeRoute::Tabs => NativeDispatchPlan::Tab(match command {
            "tab-list" => "tab-list",
            "tab-new" => "tab-new",
            "tab-switch" => "tab-switch",
            "tab-close" => "tab-close",
            _ => return None,
        }),
        NativeRoute::Console => NativeDispatchPlan::Console(match command {
            "console" => "console",
            "errors" => "errors",
            _ => return None,
        }),
        NativeRoute::Download => NativeDispatchPlan::Download(match command {
            "download" => "download",
            "downloads" => "downloads",
            _ => return None,
        }),
        route => NativeDispatchPlan::Route(route),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedNativeInvocation {
    pub route: NativeRoute,
    pub payload: Value,
}

pub fn prepare_native_invocation(
    command: &str,
    payload: &Value,
) -> Result<PreparedNativeInvocation, String> {
    let spec = native_command_spec(command)
        .ok_or_else(|| format!("Command {command:?} is not registered for native-bidi-v2"))?;
    validate_native_payload_spec(spec, payload)?;
    let route = native_dispatch_plan(command, spec.route)
        .map(|_| spec.route)
        .ok_or_else(|| format!("Command {command:?} has no native dispatch plan"))?;
    let mut effective = payload
        .as_object()
        .expect("validated native payload is an object")
        .clone();
    for field in spec.fields {
        let default_applies = matches!(
            field.required_when,
            RequiredWhen::Never | RequiredWhen::Always
        ) || condition_matches(spec.fields, field.required_when, &effective);
        if effective.contains_key(field.name) || !default_applies {
            continue;
        }
        if let Some(value) = default_json(field.default) {
            effective.insert(field.name.into(), value);
        }
    }
    let matching_rules = spec
        .rules
        .iter()
        .filter(|rule| rule_matches(spec, rule, &effective))
        .collect::<Vec<_>>();
    for rule in matching_rules {
        for default in rule.defaults {
            if !effective.contains_key(default.field) {
                if let Some(value) = default_json(default.value) {
                    effective.insert(default.field.into(), value);
                }
            }
        }
    }
    let payload = Value::Object(effective);
    validate_native_payload_spec(spec, &payload)?;
    Ok(PreparedNativeInvocation { route, payload })
}

pub fn validate_native_command(command: &str, payload: &Value) -> Result<NativeRoute, String> {
    prepare_native_invocation(command, payload).map(|invocation| invocation.route)
}

pub fn native_default_number(command: &str, field: &str) -> Option<f64> {
    native_command_spec(command)?
        .fields
        .iter()
        .find(|candidate| candidate.name == field)
        .and_then(|candidate| match candidate.default {
            DefaultValue::Integer(value) => Some(value as f64),
            DefaultValue::Number(value) => Some(value),
            _ => None,
        })
}

pub fn native_effective_default(command: &str, payload: &Value, field: &str) -> Option<Value> {
    let spec = native_command_spec(command)?;
    let object = payload.as_object()?;
    spec.rules
        .iter()
        .filter(|rule| rule_matches(spec, rule, object))
        .flat_map(|rule| rule.defaults)
        .find(|default| default.field == field)
        .and_then(|default| default_json(default.value))
        .or_else(|| {
            spec.fields
                .iter()
                .find(|candidate| candidate.name == field)
                .and_then(|candidate| default_json(candidate.default))
        })
}

pub fn native_default_u64(command: &str, field: &str) -> Option<u64> {
    native_command_spec(command)?
        .fields
        .iter()
        .find(|candidate| candidate.name == field)
        .and_then(|candidate| match candidate.default {
            DefaultValue::Integer(value) => value.try_into().ok(),
            _ => None,
        })
}

#[cfg(test)]
pub fn native_enum_values(command: &str, field: &str) -> Option<&'static [&'static str]> {
    let field = native_command_spec(command)?
        .fields
        .iter()
        .find(|candidate| candidate.name == field)?;
    scalar_parts(&field.schema).map(|(_, values, _)| values)
}

pub fn native_maximum_u64(command: &str, field: &str) -> Option<u64> {
    let field = native_command_spec(command)?
        .fields
        .iter()
        .find(|candidate| candidate.name == field)?;
    let (_, _, bounds) = scalar_parts(&field.schema)?;
    let value = bounds.maximum?;
    (value.is_finite() && value >= 0.0 && value.fract() == 0.0).then_some(value as u64)
}

#[derive(Clone, Copy, Debug)]
struct CommandMeta {
    defaults: &'static str,
    bounds: &'static str,
    classification: &'static str,
    example: &'static str,
}

mod adblock;
mod registry;
pub(crate) use registry::EVENT_KINDS;
use registry::*;

pub const NATIVE_COMMAND_COUNT: usize = NATIVE_COMMAND_SPECS.len();

pub fn native_daemon_commands() -> Vec<&'static str> {
    NATIVE_COMMAND_SPECS.iter().map(|spec| spec.name).collect()
}

mod surface;

pub(crate) use surface::{bash_completion, valid_help_action, validate_session_id};
use surface::{
    condition_matches, default_json, native_command_spec, rule_matches, scalar_parts,
    validate_native_payload_spec,
};
pub use surface::{
    help, is_native_command, manifest, mcp_tools, normalize_mcp_call, validate_native_payload,
    McpTerminal, NormalizedMcpCall,
};
#[cfg(test)]
pub use surface::{registered_examples, HTTP_COMMAND_ROUTES};
