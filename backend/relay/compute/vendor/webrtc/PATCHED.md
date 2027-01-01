# webrtc 0.21.3, patched

A copy of the `webrtc` crate 0.21.3 from crates.io with one change, in
`src/peer_connection/driver.rs` (found by Manorath):

- `poll_reads` returns whether TURN packets were read, and when they were,
  `event_loop` sends and handles events straight away. Before, the replies
  those packets caused (ACKs, handshake packets) waited for a timer of 200 ms
  to 2 s, which stalled file transfers through TURN.

Everything else is as published. The examples were left out and their entries
removed from `Cargo.toml`. Both Relay crates use this copy through
`[patch.crates-io]`. When a published version has the fix, delete this folder
and the two patch lines.
