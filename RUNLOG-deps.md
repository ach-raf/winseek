# RUNLOG — dependency round (2026-12-06)

Branch `deps/round-2026-12` (cut from `master` @ `59d12d5`, the v0.3.0 release commit).
Goal: land all 13 open dependabot PRs by bumping the deps directly (no `gh` auth on this machine).

## Steps

1. **Lint fix** — `app/ui/src/dictLogic.ts:31`: regex `[\p{L}\p{M}'’\-]` → `[\p{L}\p{M}'’-]`
   (useless escape). This was the actual cause of every red dependabot CI run. Commit `1092e01`.
2. **react / react-dom** `^19.3.1`, `@types/react` `^19.3.3`, `@types/react-dom` `^19.3.0`.
   Build + 319 UI tests pass. Commit `d2c04c3`.
3. **GitHub Actions v7** — `.github/workflows/ci.yml` (checkout ×3, setup-node ×2,
   upload-artifact ×1), `release.yml` (checkout ×1, setup-node ×1).
   **Cargo**: `flate2 1.1.11`, `kamadak-exif 0.6.2`, `pdfium-render 0.9.5`; `cargo check --workspace` OK.
   Commit `df71fa6`.
4. **vite 8.4.1 + @vitejs/plugin-react 6.3.1** — plugin-react 6 routes the React Compiler
   through rolldown, so `vite.config.ts` now uses
   `plugins: [wasm(), react(), babel({ presets: [reactCompilerPreset()] })]` with
   `@rolldown/plugin-babel 0.3.2` + `@babel/core 8`. Bundle 1300 kB → 1276 kB, tests + lint pass.
   Commit `b5f911e`.
5. **typescript 7.0.2** — native `tsc`, no type changes needed. Commit `0cb7dc6`.
6. **sha2 0.11.3** — `Cargo.toml` reqs `sha2 = "0.11"` in `crates/llama`, `app/src-tauri`,
   `tools/dictpack`. A plain `cargo update -p sha2` re-resolved half the graph (atk/gdk/wry/
   tray-icon bumps), so the lock was rebuilt by adding only the sha2-0.11 subtree
   (digest 0.11.3, block-buffer 0.12.1, crypto-common 0.2.2, hybrid-array 0.4.15,
   const-oid 0.10.3, cpufeatures 0.3.1) and disambiguating the shared dep lines.
   sha2 0.11's `digest()` output no longer implements `LowerHex`, so `preview.rs` /
   `shell/icons.rs` now go through `tier1::process::sha256_hex` (the one hex helper).
   Commit `dad52e0`.
7. **ureq 3.6.0** (dependabot asked 3.5.2; 3.6.0 is current) — API migration:
   `AgentBuilder` → `Agent::config_builder().timeout_connect/timeout_per_read/timeout_global`,
   `.set()` → `.header()`, `send_string()` → `.send()`, `Error::Status` → `Error::StatusCode`,
   `into_reader()/into_string()` → `body_mut().read_to_string()` / `into_body().into_reader()`,
   `resp.status()` → `.as_u16()`.
   Two behaviour changes had to be handled in `fetch.rs`:
   - a 20 KB body now arrives in **one** `read`, so the cancel check moved *after* the progress
     callback (a cancel request can flip the flag during the callback);
   - ureq 3 wraps its per-read timeout in `io::Error::other`, losing `TimedOut`, so
     `is_read_timeout()` also downcasts to `ureq::Error::Timeout`.
   Note: ureq 3's default rustls provider is **aws-lc-rs** (cmake + asm), replacing ring for
   this crate; `winseek_0.3.0_x64-setup.exe` grew 14.93 → 15.34 MiB.
   Commit `bfa3e7f`.
8. **typescript-eslint vs TS 7** — typescript-eslint < 8.7x hard-errors on TS 7.0 (no compiler
   API until TS 7.1). Fixed the officially documented way: `typescript` is aliased to
   `npm:@typescript/typescript6@^6.0.2` (bin `tsc6`, TS 6 API for eslint) and
   `@typescript/native` to `npm:typescript@^7.0.2` (bin `tsc` → native 7.0.2).
   Commit `145f9cc`.

## Gates (all run, all green)

- `cargo fmt --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`
- `cargo test -p winseek-llama` 97, `-p winseek-index` 56, `-p winseek-ipc` 26,
  `-p winseek-usn` 20, `-p winseek-store` 98, `-p winseek-folder` 23
- UI: `npx tsc --noEmit` (7.0.2), `npx eslint src --quiet`, `npm test` 319, `npm run build`
- `scripts\build-installer.ps1` → `winseek_0.3.0_x64-setup.exe` (15.3 MB)
