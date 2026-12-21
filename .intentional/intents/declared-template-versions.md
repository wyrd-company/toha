---
toha: minor
toha-docs: minor
---

Templates can declare `version`, one full SemVer 2.0.0 version, and read `toha_template_version`, `toha_previous.exists` and `toha_previous.version` with the `version_before` filter to give migration instructions to every existing installation. Updates and baselines that would move an entry to a lower declared version ask for confirmation in a terminal and otherwise require `--allow-downgrade`; Rust callers inspect `version_change()` on `updates::Preparation` and `Prepared`. The applied record gains line 2 with `template_version` and `render_inputs`, written once any entry needs it. Toha 0.5.x cannot read a line 2 record, so upgrade every Toha command line and embedded consumer before a template declares a version.
