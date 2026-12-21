---
toha: minor
toha-docs: minor
---

A `git` question's answer is now kept exactly as entered in `.toha.json`, user name and URL spelling included, such as `git@host:path`, `ssh://user@host/path` or `https://name@host/path`. Earlier releases stripped the user name from the record, so an update could not rebuild a file that rendered the answer and a fresh clone reported a conflict. A user name outside SSH can be a token, so Toha now warns before writing, without showing the URL, that storing a token there is insecure; let a Git credential helper supply tokens and passwords. Passwords in git URLs are still refused, and existing records keep their stripped form.
