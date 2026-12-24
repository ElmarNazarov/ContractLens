# Performance results

**Not certified.** Pass and fail below hold for this machine only:

- not the reference machine (8 vCPU, 32 GiB): 7 vCPU instead of 8, 5.0 GiB memory instead of 32

| Requirement | Target | Measured | Verdict | Certified |
|---|---|---|---|---|
| CL-NFR-07 | parse/check p95 <= 1 s on a 1000-node mapping | p95 13.7 ms (preserve_selected), 24.6 ms (bijective, with inverse) | pass | no |
| CL-NFR-10 | compile of a small mapping <= 10 s, cold and cached reported (judged on the cold p95) | cold p95 1227 ms, cached p95 247 ms | pass | no |
| CL-NFR-11 | native batch >= 10,000 records/s (1 KiB, 20 fields, exact decimals; judged on the p5 batch), WASM and wrappers published separately | native p5 632488/s, p50 690066/s; WASM p50 14183/s; Python p50 2348/s; TypeScript p50 1397/s | pass | no |
| CL-NFR-15 | API metadata p95 <= 500 ms with 50 concurrent clients while 20 admitted small verification jobs run, fair queue | p95 17.6 ms over 85793 requests, 0 errors; all jobs admitted and finished, queue fair | pass | no |
| CL-NFR-21 | backup RPO <= 15 min and restore RTO <= 2 h, with proof metadata replayed | no restore drill report given (PERF_RESTORE_REPORT) | not measured | no |

| Series | n | p5 | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|
| check, preserve_selected (ms) | 200 | 10.278 | 10.967 | 13.651 | 14.349 | 16.273 |
| check, bijective (ms) | 200 | 19.505 | 21.545 | 24.591 | 28.894 | 31.184 |
| compile, cold (ms) | 20 | 1165.533 | 1188.505 | 1226.816 | 1239.675 | 1239.675 |
| compile, cached (ms) | 20 | 225.695 | 234.538 | 246.578 | 282.644 | 282.644 |
| native (records/s) | 50 | 632488.122 | 690066.206 | 721859.352 | 731672.08 | 731672.08 |
| native, 1 thread (records/s) | 50 | 95917.883 | 105945.883 | 112972.53 | 114681.939 | 114681.939 |
| WASM (records/s) | 50 | 12694.469 | 14182.774 | 14892.956 | 14975.85 | 14975.85 |
| WASM, 1 thread (records/s) | 50 | 4141.736 | 4424.688 | 4721.472 | 4818.994 | 4818.994 |
| Python wrapper (records/s) | 50 | 2121.99 | 2347.753 | 2565.357 | 2586.044 | 2586.044 |
| Python wrapper (ms per call) | 10000 | 0.347 | 0.387 | 0.612 | 1.195 | 5.201 |
| TypeScript wrapper (records/s) | 50 | 1287.095 | 1397.409 | 1488.451 | 1494.697 | 1494.697 |
| TypeScript wrapper (ms per call) | 10000 | 0.47 | 0.579 | 1.416 | 3.087 | 5.365 |
| API, all endpoints (ms) | 85793 | 2.244 | 7.393 | 17.644 | 32.2 | 122.992 |
| API mapping (ms) | 14299 | 3.182 | 9.269 | 19.089 | 42.281 | 121.974 |
| API mapping-version (ms) | 14296 | 3.281 | 9.232 | 18.292 | 37.598 | 121.914 |
| API project (ms) | 14303 | 1.818 | 4.761 | 11.253 | 22.14 | 91.471 |
| API project-jobs (ms) | 14294 | 3.361 | 9.807 | 19.35 | 37.218 | 122.992 |
| API project-schemas (ms) | 14301 | 3.275 | 9.26 | 18.845 | 37.228 | 122.603 |
| API projects (ms) | 14300 | 1.776 | 4.3 | 10.567 | 20.888 | 91.008 |
| verification of the 20-field mapping (ms) | 20 | 98.654 | 107.965 | 111.905 | 114.3 | 114.3 |

| Machine | |
|---|---|
| CPU | Intel(R) Core(TM) Ultra 7 265KF |
| vCPU available | 7.0 |
| Host CPUs | 20 |
| Memory available (GiB) | 5.0 |
| Host memory (GiB) | 15.6 |
| Container CPU limit | 7.0 |
| Container memory limit (GiB) | 5.0 |
| OS, kernel, architecture | Debian GNU/Linux 13 (trixie), 6.18.33.2-microsoft-standard-WSL2, x86_64 |
| Load average before / after | 3.44 3.67 3.11 / 2.87 3.42 3.08 |
| CPU share in use before / after | 0.001 / 0.014 |
| Release profile | opt-level 3, lto thin, codegen-units 1 |
| WASM runtime profile | opt-level s, lto default, codegen-units 1 |
| Input seed | 20260101 |
| commit | 1617087 |
| contractlens | 0.1.0 |
| node | v20.19.2 |
| python | Python 3.13.5 |
| rustc | rustc 1.100.1 (20ddd0171 2026-11-25) |
| semantics | cl-sem-3 |
| solver | Z3 version 4.13.3 - 64 bit |
| wasmtime | 51.0.2 |
