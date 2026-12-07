# Current-render volatile attributes

Source: crates.io `dioxus-core` 0.7.10, checksum
`1b232228ada232c0adc151e41ebd9ef70cc04683db097fa0dc6015979fa01722`.

`src/diff/node.rs` uses the **new** attribute's `volatile` flag when deciding
whether to emit a write. Previously it used the old flag, so switching from
controlled to locally owned text emitted one stale write, while a deliberate
external reset to an equal VDOM value was deferred until another render.

Kanto's text controls suppress asynchronous echoes of native input and
mark only deliberate external replacements volatile. Using the current flag is
necessary both to preserve the first keystrokes and to clear/restore drafts.
Static volatility (all other existing controls) is unchanged. No JavaScript or
eval is added or changed. Kanto UI's
`primitives::controls::value::tests::current_render_controls_volatile_writes_in_the_real_vdom`
covers both transitions using the actual framework mutation stream.

The first application-only candidate failed its cold native login test; the
first write still erased the leading characters. Subsequent typing passed. Keep
that counterexample separate from acceptance of this framework correction.
