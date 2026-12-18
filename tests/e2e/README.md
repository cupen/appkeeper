# tests/e2e — 台账指针

appkeeper 的 e2e 用例本体住在 `xtask/src/e2e.rs`（`cargo run -p xtask -- e2e`），
包含 CLI 旅程、webui 生命周期、Playwright 真实浏览器段与 dev 控制台 DC1–DC12。
不在此另建同构套件，避免双份用例漂移。

旅程 ↔ 能力的映射见 `../README.md` 的覆盖清单。
