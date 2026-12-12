LESSONS (from earlier answers that failed; follow them):
- `edit.append` adds text at the very END of a file, after everything (in Rust files that is after `mod tests`). To add a line next to another line, use `edit.insert_after` with that exact line as the anchor.
- When the task gives ready-made `edit.*` calls (GIVEN EDITS), copy them into your answer unchanged.
- Dungeon `int` is a 64-bit signed integer: every literal must be between -9223372036854775808 and 9223372036854775807. `18446744073709551615` does not compile.
- Use helper functions exactly with the signatures the task gives; do not change their parameter types (e.g. pass `v`, not `v.to_u8()`, to a helper that takes `v: int`).
