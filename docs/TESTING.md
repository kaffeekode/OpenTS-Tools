# Tests

`cargo test` is green on a clean clone: tests that need machine-specific data **skip themselves** (return early) when their
input is not given. To run them:

```powershell
$env:TS_RAILWORKS = "C:\path\to\RailWorks"      # install with Assets, Content, serz64.exe (read-only use; tests write to %TEMP%)
$env:TS_TEST_DATA = "C:\path\to\testdata"       # reference files (see below)
cargo test --release -- --nocapture
```

`TS_TEST_DATA` is a folder of before/after reference files recorded from a real run (not included, proprietary game output):

| Path below `TS_TEST_DATA` | Used by |
|---|---|
| `gold3\base_*.xml`, `gold3\after_*.xml` | `tests/golden_rename_flip.rs` |
| `dead\a.xml`, `dead\b.xml` | `tests/golden_dead.rs` |
| `golden\in.xml` (and `orig.xml`) | `tests/golden_empty.rs` |
| `v2\*_before.xml`, `v2\*_after.xml` | `tests/golden_v2.rs` |
| `original_index_DTS_NL.csv` (recorded stock index of `Assets\DTS_NL`) | `tests/stock_index_real.rs` |
| `RouteIndex.csv` (recorded route index) | the route index test in `ts-core/src/tools.rs` (also needs `TS_RAILWORKS`) |
| `s6.xml`, `t1\RailWorks\Content\Routes\...`, `app_rw\` (copy of a RailWorks tree) | unit tests in `scenario_consists`, `scenario_fields`, `scenario_items`, `packaging` |

The helper is `ts-core/src/testenv.rs`. Tests that use `TS_RAILWORKS` never write into the install (they work on temp copies).
Use a copy of an install if you are unsure.
