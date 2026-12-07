use super::*;

const fn string(choices: &'static [&'static str], max: Option<usize>) -> SchemaNode {
    SchemaNode::Scalar {
        kind: ScalarType::String,
        enum_values: choices,
        bounds: Bounds {
            min_length: Some(1),
            max_length: max,
            ..NO_BOUNDS
        },
    }
}

const fn uint(min: f64, max: f64) -> SchemaNode {
    SchemaNode::Scalar {
        kind: ScalarType::Integer,
        enum_values: &[],
        bounds: Bounds {
            minimum: Some(min),
            maximum: Some(max),
            ..NO_BOUNDS
        },
    }
}

const RULE: SchemaNode = string(&[], Some(2048));
pub(super) const SHIELDS_NODE: SchemaNode = SchemaNode::Object(ObjectSpec {
    properties: &[
        FieldSpec {
            schema: string(
                &[
                    "status",
                    "set",
                    "lists",
                    "update",
                    "rules",
                    "add-rules",
                    "clear-rules",
                    "blocked",
                ],
                None,
            ),
            ..FieldSpec::new(
                "op",
                ScalarType::String,
                "Shields operation; defaults to status.",
            )
        },
        FieldSpec {
            schema: string(&["session", "account", "site", "context"], None),
            ..FieldSpec::new(
                "scope",
                ScalarType::String,
                "Policy scope; defaults to session.",
            )
        },
        FieldSpec {
            schema: string(&["off", "standard", "aggressive", "inherit"], None),
            ..FieldSpec::new(
                "level",
                ScalarType::String,
                "Blocking level; inherit clears the override.",
            )
        },
        FieldSpec {
            schema: string(&[], Some(2048)),
            ..FieldSpec::new(
                "site",
                ScalarType::String,
                "Exact hostname or HTTP(S) URL; defaults to selected tab's site.",
            )
        },
        FieldSpec::new(
            "cosmetic",
            ScalarType::Boolean,
            "Enable user-sheet cosmetic filtering.",
        ),
        FieldSpec::new(
            "scriptlets",
            ScalarType::Boolean,
            "Opt in to page-visible JavaScript scriptlets.",
        ),
        FieldSpec::new(
            "annoyances",
            ScalarType::Boolean,
            "Override annoyances and cookie-notice lists.",
        ),
        FieldSpec {
            schema: uint(0.0, MAX_SAFE_INTEGER),
            ..FieldSpec::new(
                "cursor",
                ScalarType::Integer,
                "Last seen blocked-request cursor; defaults to zero.",
            )
        },
        FieldSpec {
            schema: uint(1.0, 128.0),
            ..FieldSpec::new(
                "limit",
                ScalarType::Integer,
                "Blocked requests to return; defaults to 64.",
            )
        },
        FieldSpec {
            schema: SchemaNode::Array {
                items: &RULE,
                min_items: Some(1),
                max_items: Some(512),
            },
            ..FieldSpec::new(
                "rules",
                ScalarType::Any,
                "Add single-line ABP custom rules.",
            )
        },
    ],
    additional: AdditionalProperties::Deny,
    min_properties: None,
    max_properties: None,
});
