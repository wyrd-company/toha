---
toha: minor
toha-docs: patch
---

Template ignore and static globs now support ASCII POSIX classes such as `[[:digit:]]`. Bracket classes no longer match path separators. Use a literal slash between path components, for example `drafts/notes.txt` in place of `drafts[/]notes.txt`. Brace alternations can nest up to 100 levels.
