---
toha: patch
---

Refresh the locked dependencies of the `toha` binary, including clap 4.6.10. On Windows, when `git` is not on `PATH`, Git discovery now also looks in package-manager, Scoop and MSYS2 locations and in Git for Windows and MSYS2 installations registered in the Windows registry, after the Program Files locations it already checked.
