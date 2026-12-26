# Third-Party Software Notices

This file records software that is used by MomoBako but is not covered by any license grant for MomoBako's own source code. Each component remains subject to its own license.

## FFmpeg command-line tools

MomoBako invokes the external `ffmpeg` command-line program through the `ffmpeg-sidecar` Rust crate. When no compatible local installation is found, the current implementation may download a platform-specific FFmpeg build at runtime.

FFmpeg is a separate program. Its effective license depends on the configuration of the downloaded build. Builds that enable GPL components such as x264 or x265 are distributed under the GNU General Public License, commonly GPL-3.0-or-later. Other builds may use the LGPL. MomoBako's own license does not sublicense or replace the license of the downloaded FFmpeg programs.

A distributor that bundles, mirrors, preinstalls, or otherwise conveys an FFmpeg build with MomoBako must:

- identify the exact FFmpeg version, provider, download URL, configuration, and binary hash;
- preserve the copyright and license output reported by `ffmpeg -L`;
- include the applicable GPL/LGPL license text and third-party notices;
- provide the corresponding source code, or a compliant source offer, for the exact conveyed build when required;
- ensure that product terms do not restrict rights granted for the FFmpeg component, including rights needed to modify or replace it.

The license reported by the actual downloaded binary is authoritative. Do not describe a MomoBako distribution as entirely MIT-licensed, proprietary, or otherwise uniformly licensed when it contains an FFmpeg binary under different terms.

## ffmpeg-sidecar

`ffmpeg-sidecar` is an independent Rust wrapper used to locate, download, and launch FFmpeg command-line programs. It is distributed under the MIT License. Its MIT license does not change the license of FFmpeg itself.

## Image decoder plugin

The bundled `momobako.decoder.image` plugin uses `heic-decoder` (MIT or Apache-2.0) for HEIC, `rav1d` (BSD-2-Clause) for AVIF and `avif-parse` (MPL-2.0) for the AVIF container. HEIC images are HEVC-coded; HEVC is covered by patents in some countries, and the source license of the decoder grants no license to them. A distributor should decide whether to ship this plugin there; the application works without it.

## E-book plugin

The bundled `momobako.parser.ebook` plugin renders PDF with `hayro` (MIT or Apache-2.0) and DJVU with `djvu-rs` (MIT), reads XHTML with `html5ever` (MIT or Apache-2.0) and XML with `roxmltree` (MIT or Apache-2.0). DRM-protected books are not decrypted.

## Font plugin

The bundled `momobako.parser.font` plugin reads fonts with `ttf-parser` (MIT or Apache-2.0), unpacks WOFF and WOFF2 with `wuff` (MIT) and `brotli-decompressor` (BSD-3-Clause and MIT), draws thumbnails with `tiny-skia` (BSD-3-Clause), decodes old Mac names with `encoding_rs` (Apache-2.0 or MIT, and BSD-3-Clause) and maps files with `memmap2` (MIT or Apache-2.0). Its tests use a small subset of Noto Sans SC under the SIL Open Font License 1.1, kept beside the subset in `External/Plugins/parser-font/src/samples`; it is not part of the shipped plugin.

## 3D model plugin

The bundled `momobako.parser.model` plugin reads glTF, OBJ, STL, PLY and 3MF with its own code, and FBX with `ufbx` (MIT or public domain). It decodes textures with `image` (MIT or Apache-2.0), reads the XML inside 3MF with `quick-xml` (MIT), unpacks 3MF with `zip` (MIT) and reads old MTL files with `encoding_rs` ((Apache-2.0 or MIT) and BSD-3-Clause). Its tests check the written files with `gltf` (MIT or Apache-2.0), which is not shipped with the plugin.

## Design plugin

The bundled `momobako.parser.design` plugin reads PSD, XCF, KRA and ORA with its own code and draws the PDF inside AI files with `hayro` (MIT or Apache-2.0). It converts colours with `moxcms` (BSD-3-Clause or Apache-2.0), decodes pictures with `image` and `png` (both MIT or Apache-2.0), unpacks with `flate2` (MIT or Apache-2.0) and `zip` (MIT), reads XML with `quick-xml` (MIT) and `roxmltree` (MIT or Apache-2.0), and reads the database inside CLIP files with `rusqlite` (MIT), which contains SQLite (public domain). Other helpers are `memchr` (MIT or Unlicense), `base64` (MIT or Apache-2.0) and `encoding_rs` ((Apache-2.0 or MIT) and BSD-3-Clause).

## Program plugin

The bundled `momobako.parser.program` plugin reads programs, installers, game cartridges and Git repositories with its own code and never runs them. It opens MSI containers with `cfb` (MIT), unpacks with `zip` (MIT), `tar` and `flate2` (MIT or Apache-2.0), `lzma-rust2` (Apache-2.0) and `zstd` (MIT, with the Zstandard library under BSD-3-Clause), reads manifests with `roxmltree` and `toml` (MIT or Apache-2.0), matches names with `regex` (MIT or Apache-2.0), decodes icons with `image` (MIT or Apache-2.0) and old text with `encoding_rs` ((Apache-2.0 or MIT) and BSD-3-Clause). Its tests write MSI files with `msi` (MIT), which is not shipped with the plugin.

## Audio decoding

Audio is decoded with `symphonia` and `symphonia-opus` (both MPL-2.0); tags, covers and lyrics are read with `lofty` (MIT or Apache-2.0). The desktop now contains its own AAC decoder. Some AAC profiles are covered by patents in some countries, and the source license of the decoder grants no license to them; a distributor should check this before shipping.

## Other dependencies

Cargo and JavaScript dependencies retain the licenses declared by their respective authors. A release process should generate and ship a version-specific dependency manifest in addition to this manually maintained notice.
