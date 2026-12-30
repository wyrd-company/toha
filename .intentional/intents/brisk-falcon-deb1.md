---
toha: minor
toha-docs: minor
---

Scripts can update a project by submitting only the answers it still needs. `toha apply TEMPLATE PATH --update --unanswered-only --answers FILE`, with or without `--dry-run`, reports only the questions that no recorded or supplied answer settles, in a schema that allows no other property. An answer the template rejects is asked again with its reason, and an answer to an unknown or a skipped question is refused before anything is written. Every failure is one JSON `error` document. Rust callers use `UpdateSession::start_unanswered_only`. In every question schema, `pattern` now writes the `\x{2028}` form of a Unicode escape as `\u{2028}`, which JavaScript accepts.
