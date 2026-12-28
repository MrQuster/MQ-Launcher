<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/hero-en-dark.svg">
  <img src="docs/assets/m3/hero-en-light.svg" width="100%" alt="MQ Launcher — fast modular Minecraft launcher in Rust">
</picture>

<br/><br/>

<a href="https://github.com/MrQuster/MQ-Launcher/releases/latest"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/btn-download-en-dark.svg"><img src="docs/assets/m3/btn-download-en-light.svg" width="26.2%" alt="Download v2.9.0"></picture></a>&nbsp;&nbsp;<a href="#installation"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/btn-install-en-dark.svg"><img src="docs/assets/m3/btn-install-en-light.svg" width="21.0%" alt="Installation"></picture></a>&nbsp;&nbsp;<a href="#screenshots"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/btn-screens-en-dark.svg"><img src="docs/assets/m3/btn-screens-en-light.svg" width="21.9%" alt="Screenshots"></picture></a>&nbsp;&nbsp;<a href="CHANGELOG.md"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/btn-changelog-en-dark.svg"><img src="docs/assets/m3/btn-changelog-en-light.svg" width="21.9%" alt="Changelog"></picture></a>

<br/><br/>

[![Release](https://img.shields.io/github/v/release/MrQuster/MQ-Launcher?style=for-the-badge&color=FF682E&labelColor=14171D&label=Release)](https://github.com/MrQuster/MQ-Launcher/releases)
[![Liquid Glass](https://img.shields.io/badge/Liquid%20Glass-wgpu%20%2B%20WGSL-FF7A45?style=for-the-badge&labelColor=14171D)](#features)
[![Downloads](https://img.shields.io/github/downloads/MrQuster/MQ-Launcher/total?style=for-the-badge&color=2B614F&labelColor=14171D&label=Downloads)](https://github.com/MrQuster/MQ-Launcher/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/MrQuster/MQ-Launcher/ci.yml?style=for-the-badge&color=3E4759&labelColor=14171D&label=CI)](https://github.com/MrQuster/MQ-Launcher/actions/workflows/ci.yml)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-3E4759?style=for-the-badge&labelColor=14171D)](#installation)
[![Rust](https://img.shields.io/badge/rust-1.89%2B-3E4759?style=for-the-badge&labelColor=14171D)](#building-from-source)

[Русский](README.md) · **English**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/wave-dark.svg">
  <img src="docs/assets/m3/wave-light.svg" width="100%" alt="">
</picture>

</div>

## Features

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/features-en-dark.svg">
  <img src="docs/assets/m3/features-en-light.svg" width="100%" alt="MQ Launcher Key Features">
</picture>

</div>

- **Optical Liquid Glass (wgpu + WGSL)** — real Snell's law rim refraction, RGB chromatic dispersion, soft specular bevels, draggable magnifying glass lenses, and 3D ray-traced `Thick Glass`. Ships with 11 backdrops (10 procedural + OS transparent mode + custom image), full optics controls, interactive live preview with `Split Compare` (`CSS Blur` vs `Real Glass`), and automatic OpenGL fallback.
- **Full Instance Isolation** — dedicated `mods/`, `resourcepacks/`, `shaderpacks/`, `config/`, and `saves/` folders per profile. Supports Minecraft `1.7.10` through `26.3` (`Releases`, `Snapshots`, `Beta`, `Alpha`), `Vanilla`, `Fabric`, `Quilt`, `Forge`, and `NeoForge` loaders, world backup/restore, and crash diagnostics.
- **Modrinth & CurseForge Catalog** — browse mods, resource packs, shaders, and modpacks, queue batches with automatic shared-dependency deduplication, import `.mrpack`/`.zip` files, and update or toggle installed content right inside each instance.
- **Zero-Friction Accounts** — Microsoft (OAuth2 Device Code Flow) and Ely.by (OAuth2 + PKCE S256 with `authlib-injector`) work out of the box with no manual client setup, alongside offline profiles with skin previews.

---

## Screenshots

### Optical Liquid Glass

<div align="center">

| Instances (Silk Glass) | Optics Studio & Live Preview |
| :---: | :---: |
| ![Liquid Glass instances](docs/assets/screenshots/08-instances-liquid-glass.png) | ![Liquid Glass settings and live preview](docs/assets/screenshots/09-settings-liquid-glass.png) |

| Split Compare: CSS Blur vs Real Glass | Ember Backdrop |
| :---: | :---: |
| ![CSS Blur vs Real Glass comparison](docs/assets/screenshots/10-liquid-glass-split.png) | ![Liquid Glass Ember backdrop](docs/assets/screenshots/11-instances-glass-ember.png) |

</div>

### Core Launcher Screens

<div align="center">

| Instances | Instance Mods |
| :---: | :---: |
| ![Instances screen](docs/assets/screenshots/01-instances.png) | ![Instance mods management](docs/assets/screenshots/02-detail-mods.png) |

| Catalog & Batch Queue | Accounts |
| :---: | :---: |
| ![Modrinth and CurseForge catalog](docs/assets/screenshots/04-catalog.png) | ![Accounts manager](docs/assets/screenshots/05-accounts.png) |

</div>

<details>
<summary>More screenshots: shaders, Matte Dark, and Light Clean</summary>

<div align="center">

| Shader Management | Matte Dark Theme |
| :---: | :---: |
| ![Shader management inside an instance](docs/assets/screenshots/03-shaders.png) | ![Customization studio Matte Dark](docs/assets/screenshots/06-settings-matte.png) |

| Light Clean Theme |
| :---: |
| ![Light Clean theme](docs/assets/screenshots/07-settings-light.png) |

</div>

</details>

---

## Installation

Prebuilt binaries and `SHA256SUMS` checksums are published on [GitHub Releases](https://github.com/MrQuster/MQ-Launcher/releases/latest).

### Windows 10 / 11 (x64)

Quick one-line PowerShell installation:

```powershell
irm https://github.com/MrQuster/MQ-Launcher/releases/latest/download/install.ps1 | iex
```

Or download directly from Releases:
- **Installer:** `MQ-Setup-2.9.0-x64.exe`
- **Portable:** `mq-windows-x86_64-portable.zip` (`packaging/winget` and `packaging/scoop` manifests are also included)

> [!TIP]
> Placing `portable.flag` next to `mq.exe` keeps all instances, settings, and cache self-contained beside the executable.

### Arch Linux (x86_64), maintenance release 2.9.0-2

Native system package with the December 28 fixes, a desktop entry and checksum verification. No Rust compiler or Cargo required.

```bash
bash -lc 'd=$(mktemp -d) && cd "$d" && b=https://github.com/MrQuster/MQ-Launcher/releases/download/v2.9.0-2 && p=mq-launcher-2.9.0-2-x86_64.pkg.tar.zst && curl -fLsS "$b/$p" -o "$p" && curl -fLsS "$b/SHA256SUMS" -o SHA256SUMS && sha256sum -c SHA256SUMS && sudo pacman -U "$p"'
```

### Linux (x86_64)

One-line installer with SHA-256 verification and desktop entry integration:

```bash
curl -fsSL https://github.com/MrQuster/MQ-Launcher/releases/latest/download/install.sh | sh
```

Standalone binaries (`mq-linux-x86_64`), tarballs (`mq-linux-x86_64.tar.gz`), and Arch packaging ([`packaging/PKGBUILD`](packaging/PKGBUILD)) are also available.

---

## Security & Privacy

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/security-en-dark.svg">
  <img src="docs/assets/m3/security-en-light.svg" width="100%" alt="MQ Launcher Security & Privacy">
</picture>

</div>

Further reading: [SECURITY.md](docs/SECURITY.md) · [PRIVACY.md](docs/PRIVACY.md) · [THREAT_MODEL.md](docs/THREAT_MODEL.md) · [FAQ.md](docs/FAQ.md)

---

## Building from Source

<details>
<summary>Developer instructions (Rust 1.89+)</summary>

Requires Rust toolchain `1.89+` (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)).

```bash
# 1. Clone repository
git clone https://github.com/MrQuster/MQ-Launcher.git
cd MQ-Launcher

# 2. Run desktop UI
cargo run -p mq-cli -- ui

# 3. Build release binary
cargo build --release -p mq-cli

# 4. Run formatting, Clippy, and test suite
./scripts/verify.sh
```

The release binary is emitted at `target/release/mq` (`target\release\mq.exe` on Windows). Build dependencies and contributor guidelines are documented in [CONTRIBUTING.md](CONTRIBUTING.md).

</details>

---

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/m3/wave-dark.svg">
  <img src="docs/assets/m3/wave-light.svg" width="100%" alt="">
</picture>

</div>

MQ builds on open specifications and community tooling from [Modrinth](https://modrinth.com/), [Ely.by](https://ely.by/), [authlib-injector](https://github.com/yushijinhun/authlib-injector), [Fabric](https://fabricmc.net/), [Quilt](https://quiltmc.org/), and [NeoForge](https://neoforged.net/). Third-party crate licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Author: [MrQuster](https://github.com/MrQuster). MQ Launcher is an independent open-source project and is not affiliated with or endorsed by Mojang Studios or Microsoft Corporation. Playing on servers with `online-mode=true` requires an official Minecraft account.
