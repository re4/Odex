# Rust dependency patches

The engine and desktop share [one Cargo workspace](../engine/Cargo.toml).
Its `[patch.crates-io]` entries use these local sources until compatible
releases are available. The manifests are standalone and disable publishing.
The checksums below identify the original crates.io archives.

## ptr_hash 2.1.5

[Upstream](https://github.com/RagnarGrootKoerkamp/PtrHash/tree/cc5d92317cad545053e9e8bf426611db451fa1fe)
· [MIT license](ptr_hash/LICENSE)

SHA-256 `0d2381547e2e36c72a455c1cc418d5c60ecd6e94f4819d7560456108e99a4efa`

Hugging Face Tokenizers uses `ptr_hash` through `tk-encode`. The sole source
change in `src/hash.rs` switches the two FxHash aliases to `rustc_hash::FxHasher`
as suggested by [RustSec](https://rustsec.org/advisories/RUSTSEC-2025-0057.html).
The tokenizer uses `NoHash` for its own precomputed keys. The manifest drops
example targets and workspace profile settings. The license comes from the
upstream commit because the crate archive omitted it.

Remove this patch once the tokenizer dependency tree no longer pulls in
`fxhash`. Check legacy tokenizer files with `cargo test -p odex-llm tokenizer`.

## tauri-plugin-single-instance 2.5.5

[Upstream](https://github.com/tauri-apps/plugins-workspace/tree/128190689dbe59b59d344e01bf07b00862aa3791/plugins/single-instance)
· [MIT](tauri-plugin-single-instance/LICENSE_MIT)
· [Apache 2.0](tauri-plugin-single-instance/LICENSE_APACHE-2.0)

SHA-256 `726b6da0dd5bd1344f84f4108a622c07d01923baacb5c803a605189672c5352f`

Only `src/platform_impl/linux.rs` differs from the released Rust sources. It
comes from [Tauri PR 3759](https://github.com/tauri-apps/plugins-workspace/pull/3759)
at revision `f88a7fdae2e6467803a5ac7fd5cc58f066b4eb58`. The manifest uses the
corresponding Tokio and zbus 6 features. This keeps argument forwarding and
instance locking while dropping standalone `zvariant`, `zvariant_derive` and
`zbus_names`. Only library sources and licenses are included.

Remove this patch when Tauri publishes a compatible plugin using zbus 6 or
newer. Verify that a second launch still focuses the first window and passes
along an `odex://` link.

## Checking an update

Run Cargo from `engine/`. Remove the relevant patch entry, run
`cargo update -p <crate>`, then check `cargo tree --workspace --target all`,
`cargo audit --deny unmaintained` and `cargo test --workspace --locked`.
Delete the corresponding local copy and update the notice when the checks pass.
