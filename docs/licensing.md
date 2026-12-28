# Licensing and source information / 许可证与源码

Copyright (c) 2026 anyOne contributors.

The anyOne project source and combined application are licensed under GNU Affero General Public License version 3 only (SPDX: AGPL-3.0-only). See the full license in [LICENSE](../LICENSE). Earlier versions and copies released under MIT keep their original terms; the [historical MIT notice](licenses/anyOne-historical-MIT.txt) is preserved, not a second license grant for new contributions. Third-party materials retain their respective copyright and license terms. Product names, service marks and third-party agent logos identify their respective products and do not imply endorsement or a trademark license.

AGPL allows commercial use, modification and redistribution, subject to its conditions. In particular, distribution of covered modified programs requires the corresponding source to be made available under the applicable terms; section 13 also applies when users interact with a covered modified version remotely over a network.

## Corresponding source

The [release page](https://github.com/JS-banana/anyOne/releases) links to the exact source commit matching each distribution. The distributed app also contains `Contents/Resources/anyOne-SOURCE.txt` with the matching commit, downloadable archive and build guide links. The repository includes the application, Rust core, helper processes, lockfiles and scripts to build and install the app; see [CONTRIBUTING.md](../CONTRIBUTING.md). Use the following upstream source revisions and licenses with those scripts:

- libghostty-vt 1.0.2: [source tag vt-1.0.2](https://github.com/ghostty-org/ghostty/tree/vt-1.0.2), [linked/build dependency and source report](https://github.com/ghostty-org/ghostty/blob/vt-1.0.2/deps/libghostty-vt-third-party.json), [pinned dependency sources](https://github.com/ghostty-org/ghostty/blob/vt-1.0.2/deps/packages.json). The static library is MIT; upstream lists linked highway (BSD-3-Clause selected), simdutf (MIT selected), translate_c (MIT), uucode (MIT plus Unicode-3.0 and its accompanying notices) and wuffs (MIT selected). Their license terms are in `licenses/`.
- Rust dependencies: [Cargo.lock](../Cargo.lock) pins package versions and registry checksums. The accompanying `licenses/rust-dependencies.txt` collects notices for the macOS arm64 normal dependency graph (MIT where offered, Apache-2.0 for similar, and the additional Unicode license for unicode-ident). The notice file records the lockfile digest so dependency changes trigger a license review. cbindgen (MPL-2.0) is a build-time tool rather than an application dependency; its source is available from the pinned registry package. See [crates.io](https://crates.io/) for registry package source archives.
- Sparkle 2.11.0: [source tag](https://github.com/sparkle-project/Sparkle/tree/2.11.0). The updater's original complete distribution LICENSE is included separately as `Contents/Resources/Sparkle-LICENSE`. macOS system frameworks are provided separately by Apple.

When updating a dependency, review its source, license and notices against the exact new version and update the bundled notices before distributing. The third-party icons identify their own respective services; their rights are not re-licensed by this project.

## 中文说明

项目整体采用 AGPL-3.0-only。已经按 MIT 发布的历史版本仍然适用原许可证，不追溯撤销。AGPL 并非禁止商业使用；分发修改后的受保护作品须遵守相应源码提供义务，通过网络与修改后的受保护版本交互时还须遵守第 13 条。第三方库及素材仍保留原许可和版权声明。本项目许可不授予第三方产品名称或标识的商标权。

正式 ZIP / DMG 中的应用内附许可证、第三方声明及准确源码提交链接。构建脚本、依赖锁文件与上游源码位置见上文；依赖更新时应同步审查并更新第三方声明。以 [AGPL 原文](../LICENSE) 为准，本说明不是额外限制。
