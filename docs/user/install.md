---
title: Install Toha
order: 3
install: true
product: toha
relationships:
  describes: toha
  references: command-line-interface
---

Choose one installation method for your platform to install the `toha` command-line tool, or add the Rust library crate.

![Terminal output showing toha --version and toha --help](assets/install.png)

## Homebrew (macOS or Linux)

```sh
brew install wyrd-company/tools/toha
```

## APT (Debian or Ubuntu)

Add the Wyrd Company package repository, then install Toha:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://repo.wyrd.foo/pubkey.asc |
  sudo tee /etc/apt/keyrings/wyrd-company.asc >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/wyrd-company.asc] \
https://repo.wyrd.foo/apt stable main" |
  sudo tee /etc/apt/sources.list.d/wyrd-company.list >/dev/null
sudo apt update
sudo apt install toha
```

## RPM (Fedora and other DNF systems)

```sh
sudo curl -fsSL https://repo.wyrd.foo/wyrd.repo -o /etc/yum.repos.d/wyrd.repo
sudo dnf install toha
```

## Arch Linux (AUR)

```sh
paru -S toha-bin
```

## Cargo (any supported Rust platform)

If you have Rust and Cargo installed, build the CLI from the published crate:

```sh
cargo install toha
```

## Release archive (Linux, macOS, or Windows)

Download the archive for your system from the [latest GitHub release](https://github.com/wyrd-company/toha/releases/latest). The release includes Linux and macOS tarballs, Windows zip archives, and `SHA256SUMS`. Check the download against `SHA256SUMS`, extract it, and put the `toha` executable on your `PATH`.

## Rust library

To embed Toha as a Rust library without CLI dependencies, run:

```sh
cargo add toha --no-default-features
```

## Verify the installation

Confirm that `toha` is on your `PATH` and check the installed version and command list:

```sh
toha --version
toha --help
```

`toha --version` prints `toha <VERSION>`, and `toha --help` lists the `templates`, `skills`, `stage`, `continue`, `abort`, and `apply` commands. You can also test the bundled offline demo template without creating any files:

```sh
toha apply toha-demo ./notes --dry-run
```

Continue with [Build your first template](first-template.md) for the CLI tutorial, or [Run an interview from Rust](rust-library-tutorial.md) for the Rust library tutorial.
