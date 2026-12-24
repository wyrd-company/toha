// ---
// relationships:
//   validates: architecture
//   references: build
// ---
//! Execute the release workflow's artifact boundary without network or publication.
#![cfg(target_os = "linux")]

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::TempDir;

const VERSION: &str = "1.2.3";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn steps<'a>(workflow: &'a Value, job: &str) -> &'a [Value] {
    workflow["jobs"][job]["steps"].as_array().unwrap()
}

fn executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn shell(root: &Path, script: &str, env: &[(&str, &str)]) -> Result<String, String> {
    let output = Command::new("bash")
        .args(["-euo", "pipefail", "-c", script])
        .current_dir(root)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .envs(env.iter().copied())
        .output()
        .unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(format!(
            "workflow shell failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

fn fixture() -> TempDir {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("scripts/release")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!("[package]\nversion = \"{VERSION}\"\n"),
    )
    .unwrap();
    fs::write(root.join("LICENSE"), "fixture license\n").unwrap();
    fs::write(root.join("README.md"), "fixture readme\n").unwrap();
    fs::write(
        root.join("scripts/release/create-manifest.py"),
        include_str!("../scripts/release/create-manifest.py"),
    )
    .unwrap();
    fs::write(
        root.join("scripts/release/nfpm.yml"),
        include_str!("../scripts/release/nfpm.yml"),
    )
    .unwrap();
    executable(
        &root.join("bin/git"),
        &format!("#!/bin/bash\n[[ \"$*\" == 'rev-parse HEAD' ]]\nprintf '%s\\n' '{COMMIT}'\n"),
    );
    // Stub only the external package builder. The workflow stages and archives real files.
    executable(
        &root.join("bin/go"),
        "#!/bin/bash\nset -euo pipefail\ncase \"$*\" in\n  'env GOPATH') printf '%s/go\\n' \"$PWD\" ;;\n  'install github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.47.0') ;;\n  *) exit 1 ;;\nesac\n",
    );
    fs::create_dir_all(root.join("go/bin")).unwrap();
    executable(
        &root.join("go/bin/nfpm"),
        "#!/bin/bash\nset -euo pipefail\n[[ $1 == package && $2 == --config && $3 == */scripts/release/nfpm.yml && $4 == --packager && $6 == --target ]]\nprintf 'fixture %s %s %s\\n' \"$RELEASE_VERSION\" \"$PACKAGE_ARCH\" \"$5\" > \"$7\"\n",
    );
    fs::write(
        root.join("scripts/release/verify-linux-elf.py"),
        include_str!("../scripts/release/verify-linux-elf.py"),
    )
    .unwrap();
    executable(
        &root.join("bin/cargo"),
        r#"#!/bin/bash
set -euo pipefail
[[ "$*" == "zigbuild --release --locked --target $RELEASE_TARGET.2.17" ]]
[[ "$LIBCURL_NO_PKG_CONFIG" == 1 && "$LIBZ_SYS_STATIC" == 1 ]]
mkdir -p "target/$RELEASE_TARGET/release"
printf '#!/bin/bash\nprintf "toha 1.2.3\\n"\n' > "target/$RELEASE_TARGET/release/toha"
chmod +x "target/$RELEASE_TARGET/release/toha"
"#,
    );
    executable(
        &root.join("bin/readelf"),
        r#"#!/bin/bash
set -euo pipefail
[[ "$*" == "--wide --version-info --dynamic target/$RELEASE_TARGET/release/toha" ]]
[[ -x "target/$RELEASE_TARGET/release/toha" ]]
printf '%s\n' '  (NEEDED) Shared library: [libc.so.6]' "  Name: GLIBC_${GLIBC_FLOOR:-2.17}"
"#,
    );
    fixture
}

fn transport_commands_contract(ci: &Value, taskfile: &Value) -> Result<(), String> {
    for (runner, task_platform) in [
        ("Linux", "linux"),
        ("macOS", "darwin"),
        ("Windows", "windows"),
    ] {
        for driver in ["CI", "Task"] {
            let fixture = fixture();
            let root = fixture.path();
            executable(
                &root.join("bin/cargo"),
                "#!/bin/bash\nprintf '%s\\n' \"$*\" >> cargo-invocations\n",
            );
            let mut output = String::new();
            if driver == "CI" {
                let job = if runner == "Linux" {
                    "test"
                } else {
                    "platforms"
                };
                for step in steps(ci, job).iter().filter(|step| {
                    step["name"]
                        .as_str()
                        .is_some_and(|name| name.contains("Git transport"))
                }) {
                    let condition = step["if"].as_str().unwrap_or("");
                    let enabled = match condition {
                        "" => true,
                        "runner.os != 'Windows'" => runner != "Windows",
                        "runner.os == 'Windows'" => runner == "Windows",
                        _ => {
                            return Err(format!("unsupported CI transport condition: {condition}"));
                        }
                    };
                    if enabled {
                        output.push_str(&shell(root, step["run"].as_str().unwrap(), &[])?);
                    }
                }
            } else {
                for command in taskfile["tasks"]["test:network"]["cmds"]
                    .as_array()
                    .unwrap()
                {
                    let (script, enabled) = if let Some(script) = command.as_str() {
                        (script, true)
                    } else {
                        let enabled = command["platforms"].as_array().is_none_or(|platforms| {
                            platforms.iter().any(|platform| platform == task_platform)
                        });
                        (command["cmd"].as_str().unwrap(), enabled)
                    };
                    if enabled {
                        output.push_str(&shell(root, script, &[])?);
                    }
                }
            }
            let invocations =
                fs::read_to_string(root.join("cargo-invocations")).unwrap_or_default();
            let https = invocations
                .lines()
                .filter(|line| line.contains("--test source_https "))
                .count();
            let ssh = invocations
                .lines()
                .filter(|line| line.contains("--test source_ssh "))
                .count();
            if https != 1 || ssh != usize::from(runner != "Windows") {
                return Err(format!(
                    "{driver} {runner} must run HTTPS and only Unix SSH checks: {invocations}"
                ));
            }
            if runner == "Windows" && !output.contains("Windows SSH coverage is skipped") {
                return Err(format!(
                    "{driver} must report Windows SSH coverage is skipped"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn transport_commands_report_unix_ssh_coverage_and_windows_skip() {
    let ci = serde_norway::from_str(include_str!("../.github/workflows/ci.yml")).unwrap();
    let taskfile = serde_norway::from_str(include_str!("../Taskfile.yml")).unwrap();
    transport_commands_contract(&ci, &taskfile).unwrap();
}

#[test]
fn transport_command_mutations_expose_windows_ssh_false_coverage() {
    let ci: Value = serde_norway::from_str(include_str!("../.github/workflows/ci.yml")).unwrap();
    let taskfile: Value = serde_norway::from_str(include_str!("../Taskfile.yml")).unwrap();
    let mut all_platforms = ci.clone();
    for step in all_platforms["jobs"]["platforms"]["steps"]
        .as_array_mut()
        .unwrap()
    {
        if step["name"] == "Local Unix SSH Git transport check" {
            step.as_object_mut().unwrap().remove("if");
        }
    }
    assert!(
        transport_commands_contract(&all_platforms, &taskfile)
            .unwrap_err()
            .contains("CI Windows")
    );
    let mut no_skip = ci.clone();
    no_skip["jobs"]["platforms"]["steps"]
        .as_array_mut()
        .unwrap()
        .retain(|step| step["name"] != "SSH Git transport coverage is unavailable on Windows");
    assert!(
        transport_commands_contract(&no_skip, &taskfile)
            .unwrap_err()
            .contains("CI must report Windows SSH")
    );
    let mut all_platforms = taskfile.clone();
    for command in all_platforms["tasks"]["test:network"]["cmds"]
        .as_array_mut()
        .unwrap()
    {
        if command["cmd"]
            .as_str()
            .is_some_and(|command| command.contains("source_ssh"))
        {
            command.as_object_mut().unwrap().remove("platforms");
        }
    }
    assert!(
        transport_commands_contract(&ci, &all_platforms)
            .unwrap_err()
            .contains("Task Windows")
    );
    let mut no_skip = taskfile.clone();
    no_skip["tasks"]["test:network"]["cmds"]
        .as_array_mut()
        .unwrap()
        .retain(|command| {
            !command["cmd"]
                .as_str()
                .is_some_and(|command| command.contains("Windows SSH coverage"))
        });
    assert!(
        transport_commands_contract(&ci, &no_skip)
            .unwrap_err()
            .contains("Task must report Windows SSH")
    );
}

const BUILD: &str = include_str!("../scripts/release/build.sh");
const HANDOFF: &str = include_str!("../scripts/release/prepare-package-handoff.sh");

fn build_linux(root: &Path, arch: &str, glibc_floor: &str) -> Result<String, String> {
    shell(
        root,
        BUILD,
        &[
            ("GITHUB_REF_TYPE", "tag"),
            ("GITHUB_REF_NAME", VERSION),
            ("REHEARSAL", "false"),
            ("RELEASE_TARGET", &format!("{arch}-unknown-linux-gnu")),
            ("OUTPUT_DIRECTORY", "dist"),
            ("GLIBC_FLOOR", glibc_floor),
        ],
    )
}

#[test]
fn release_linux_builds_stage_root_archives_and_packages() {
    for (arch, package_arch) in [("x86_64", "amd64"), ("aarch64", "arm64")] {
        let fixture = fixture();
        let root = fixture.path();
        build_linux(root, arch, "2.18").expect_err("incompatible glibc must stop packaging");
        assert_eq!(fs::read_dir(root.join("dist")).unwrap().count(), 0);
        build_linux(root, arch, "2.17").unwrap();
        let stem = format!("toha_{VERSION}_linux_{arch}");
        let members = shell(root, &format!("tar -tzf dist/{stem}.tar.gz"), &[]).unwrap();
        let mut members: Vec<_> = members.lines().filter(|line| *line != "./").collect();
        members.sort_unstable();
        assert_eq!(members, ["./LICENSE", "./README.md", "./toha"]);
        for format in ["deb", "rpm"] {
            let package = fs::read_to_string(root.join(format!("dist/{stem}.{format}"))).unwrap();
            assert_eq!(
                package,
                format!("fixture {VERSION} {package_arch} {format}\n")
            );
        }
    }
}

#[test]
fn package_handoff_rejects_missing_or_changed_staged_assets() {
    let fixture = fixture();
    let root = fixture.path();
    for arch in ["x86_64", "aarch64"] {
        build_linux(root, arch, "2.17").unwrap();
    }
    shell(root, "cd dist && sha256sum toha_* > SHA256SUMS", &[]).unwrap();

    let run = || {
        shell(
            root,
            &format!("set -- dist\n{HANDOFF}"),
            &[
                ("RELEASE_TAG", VERSION),
                ("GITHUB_SHA", COMMIT),
                ("RUNNER_TEMP", root.to_str().unwrap()),
            ],
        )
    };

    run().unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join("release-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["source"]["commit"], COMMIT);
    assert_eq!(manifest["tag"], VERSION);
    let artifacts = manifest["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 6);
    for artifact in artifacts {
        let name = artifact["filename"].as_str().unwrap();
        let bytes = fs::read(root.join("dist").join(name)).unwrap();
        assert_eq!(artifact["sha256"], hex::encode(Sha256::digest(bytes)));
    }

    let checksum_file = root.join("dist/SHA256SUMS");
    let checksums = fs::read_to_string(&checksum_file).unwrap();
    let filename = format!("toha_{VERSION}_linux_aarch64.deb");
    fs::write(
        &checksum_file,
        checksums
            .lines()
            .filter(|line| !line.ends_with(&filename))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    assert!(run().unwrap_err().contains("Expected exactly one checksum"));
    fs::write(checksum_file, checksums).unwrap();
    fs::write(root.join("dist").join(filename), "changed bytes").unwrap();
    assert!(run().unwrap_err().contains("FAILED"));
}

#[test]
fn release_hooks_use_the_chain_and_its_own_build_artifacts() {
    let release: Value =
        serde_norway::from_str(include_str!("../.github/workflows/release.yml")).unwrap();
    let build: Value =
        serde_norway::from_str(include_str!("../.github/workflows/build.yml")).unwrap();
    let packages: Value =
        serde_norway::from_str(include_str!("../.github/workflows/publish-packages.yml")).unwrap();
    let publisher: Value =
        serde_norway::from_str(include_str!("../.github/workflows/publish-crates-io.yml")).unwrap();
    let applied: Value = serde_json::from_str(include_str!("../.toha.json")).unwrap();

    assert_eq!(applied["applications"][0]["answers"]["approval"], false);
    assert!(release["jobs"].get("approve").is_none());
    assert!(release["jobs"].get("request-approval").is_none());
    assert_eq!(
        release["jobs"]["publish-crates-io"]["permissions"]["id-token"],
        "write"
    );
    let auth = steps(&publisher, "publish")
        .iter()
        .find(|step| step["id"] == "crates-auth")
        .unwrap();
    assert!(
        auth["uses"]
            .as_str()
            .unwrap()
            .starts_with("rust-lang/crates-io-auth-action@")
    );

    let hook = &release["jobs"]["hook-packages"];
    assert_eq!(hook["uses"], "./.github/workflows/publish-packages.yml");
    assert!(
        hook["needs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|job| job == "publish-github-release")
    );
    let upload = steps(&build, "prepare")
        .iter()
        .find(|step| step["with"]["name"] == "prepared-release-files")
        .unwrap();
    let download = steps(&packages, "packages")
        .iter()
        .find(|step| step["with"]["name"] == "prepared-release-files")
        .unwrap();
    assert_eq!(
        upload["with"]["path"],
        "${{ runner.temp }}/prepared-release/"
    );
    assert_eq!(
        download["with"]["path"],
        "${{ runner.temp }}/prepared-release"
    );
    assert!(download["with"].get("run-id").is_none());
    assert!(download["with"].get("repository").is_none());
}

#[test]
fn windows_import_guard_rejects_the_redistributable() {
    let fixture = fixture();
    let root = fixture.path();
    executable(&root.join("bin/llvm-readobj"), "#!/bin/bash\ncat imports\n");
    let run = || {
        shell(
            root,
            &format!(
                "set -- toha.exe\n{}",
                include_str!("../scripts/release/verify-windows-imports.sh")
            ),
            &[],
        )
    };
    fs::write(root.join("imports"), "  Name: kernel32.dll\n").unwrap();
    run().unwrap();
    for library in ["VCRUNTIME140.dll", "vcruntime140_1.dll", "MSVCP140.dll"] {
        fs::write(
            root.join("imports"),
            format!("  Name: kernel32.dll\n  Name: {library}\n"),
        )
        .unwrap();
        assert!(run().unwrap_err().contains(library));
    }
}
