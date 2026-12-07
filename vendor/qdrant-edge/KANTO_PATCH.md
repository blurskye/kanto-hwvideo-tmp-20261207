# Kanto Bot patch

This is `qdrant-edge` 0.8.0 from crates.io, vendored under its Apache-2.0 license.

The only dependency change removes `parking_lot/deadlock_detection`. Dioxus Server enables
`parking_lot/send_guard`; upstream `parking_lot` intentionally rejects enabling both features in
one process. Qdrant Edge does not require deadlock detection for correctness, so Kanto Bot disables
that diagnostic feature while retaining `arc_lock` and `serde`.

The WAL explicitly unlocks its directory on drop. On Unix, closing the descriptor
alone leaves the flock held if a concurrent fork inherited a copy before exec.
The WAL releases the lock before the shard returns control to Kanto.

Update procedure:

1. replace this directory with the reviewed crates.io release;
2. remove `deadlock_detection` from the `parking_lot` features in `Cargo.toml` and
   `Cargo.toml.orig`;
3. retain explicit WAL unlocking if it is not upstream, and restore this note;
4. run the Qdrant Edge round-trip and concurrent reopen tests and the complete workspace checks.
