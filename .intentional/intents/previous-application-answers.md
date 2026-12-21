---
toha: minor
toha-docs: minor
---

Templates can read the answers the replaced application recorded through `toha_previous.answers`, for example to give one-time instructions about a setting a new release no longer asks for. A fresh apply, a new `--like` target and a first baseline see an empty map. When an update gives a skipped question its recorded answer, that answer still drives only that one update, and the applied record now keeps it in `render_inputs` for one update, along with any previous answers the template read, so the next update can rebuild the merge base from a fresh clone. Reading only `toha_previous.version` or `toha_previous.exists` keeps no answers. An update whose recorded answer, or `--answers` override, no longer fits a question now names that source, the question and the expected answer instead of calling it a configured default.
