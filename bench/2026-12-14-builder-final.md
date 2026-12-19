# Builder final comparison — 2026-12-14

Issue #161 closes the measurement task for the builder performance track under
parent #144. It reconciles the landed compact builder in
`baabc3693c062d26b9eb788c67f31b1955c09718` (#170) with the original
word-per-byte builder, the intermediate steps and the numerical goals stated
in the [2026-10-26 baseline](builder-phases/2026-10-26.md). No source behaviour,
release version or dependency changes in this report.

## Final source and environment

The final tree is `baabc3693c062d26b9eb788c67f31b1955c09718`, whose tree is
identical to the pre-merge #170 candidate
`ba1b3263e3edc550004cf88546401d2f03857093`. The direct original-to-final
baseline is `2cf4cd2ff0635858864b64d18b6afdb60a027752` (before #154). The
final-step baseline is `f7445995b4a48e75be3a70a8fbf1aa40819beb5b` (#169,
whose public `Builder` still used the old word-per-byte representation).

All fresh runs happened on 2026-12-14 on host `carbon`, an Intel Core Ultra 7
265H with 16 logical CPUs, Linux 7.3.4, glibc 2.44. Every process was pinned
to CPU 2 inside allowed affinity 0–15. Tools: GCC 16.2.0,
rustc 1.102.0-nightly (5f4effd57 2026-11-13), Python 3.14.10, OpenJDK 21.0.13;
Slopium reports 0.17.0 from the unchanged manifest. Load averages were
4.58/3.28/2.76 before and 4.26/3.65/2.97 after the final-step matrix, and
4.05/3.88/3.15 before and 8.00/5.10/3.69 after the original-to-final matrix;
unrelated host activity is not controlled. Absolute times differ from the
2026-10-28 reports because the toolchain, kernel and load differ; only rows
within one paired run are compared.

Identities and raw outputs (ignored build output under `bench/results/`):

| Input | SHA-256 |
| --- | --- |
| original `2cf4cd2` compiler | `64ae184cf2c678ba69a032c2608570535572d09c9c69b99723919362cb8f5b8a` |
| `f744599` (#169) compiler | `b79b31b9834fb0e8683d334d505a2139b630a7e2d0a31a366eed9fa929844c10` |
| final `baabc36` compiler | `07c7814919853ad159389bc2c426cbdc00a4022363666d6dc175fa8b0d555ca7` |
| original library/runtime | `98f2e14fdad10aa514b7f045fa6609098bbea00101f8f93f8aabeecadd3aa890` |
| #169 library/runtime | `4995f5a79927f80e71ed66866db78d150211bb601100e2b5bca15b401ced03f2` |
| final library/runtime | `2a2efc2b2ae71864b6d6ca94d596ffbe0958f559711396b87860b93a8be6c5d0` |
| original-to-final report.json | `4be899da797c923a88a30b2991700f3c38655b2d2df9f29d97a8f3ef013d4b1c` |
| original checksum repeat report.json | `2a526f86177a8af1e0f1214b3dfac47826b4f53bfed1bbf2037360790934e78e` |
| #169-to-final report.json | `8613ebfa46bf68218af6ffa2a4cea6d74f37498b88f71ae897ae3c5a97d31915` |
| warm small repeat report.json | `7f0fd697ad72ec7912fc9ed942aa5e34d57045317e693dd9ac79c4f15033021f` |
| full-suite run JSON | `b302e9c1063b6cc7f4b1189ee6bcd93d54e731a4315cfcd293c8d2a3f043303c` |
| comparison script | `9824ce1c4146f5067d1e172d90cef2b7098c4777f2fb752f066f53a46f52fa01` |

## What was measured

- `bench/run.py` on final source: the seven unchanged kernels in Slopium, C,
  Rust, Python and Java, ten measured iterations and one warmup per cell.
  Every language's output agreed before timing; all runs exited zero.
- `bench/builder-phases/compare.py --compact` from original `2cf4cd2` to
  final `baabc36`: 31 workloads (records and short/long integers at
  1,000/50,000/250,000 items, 1/5/7/8/9/64/4096-byte pieces at 8 KiB/512 KiB/
  4 MiB, and the original control), two warmed rounds of three warmups and
  fifteen interleaved samples of before/after/C/Rust. All 3,720 measured
  processes, 744 warmups and 30 empty startup controls were checked; every
  process produced the independently computed byte length and checksum. The
  code under test has no read pass or timing output.
- The same matrix from `f744599` (#169) to final `baabc36`: another 3,720
  checked measured processes, 744 warmups and 30 startup controls. This
  isolates the public compact-storage integration (#170).
- Warm small-case repeat: eight 1,000-item/8 KiB workloads with 100 documents
  per process, first five intervals discarded, 960 measured processes and all
  outputs checked. C and Rust controls use the same repetition.
- Historical per-step evidence in the linked #153, #154, #155, #157–#160
  reports remains as recorded there; no historical report was rewritten.

No wall-time threshold is added to correctness CI.

## Original-to-final result

All 31 paired workloads improved or tied in whole-process wall time: the
change range is **-80.4% to +0.2%**, with the only non-improving round being
`pieces-8192-4096` round 2 at +0.2% (2.153→2.157 ms, within the small-process
noise floor). Peak RSS changed from -83.1% to 0.0%; 8 KiB workloads sit at the
1,996 KiB process floor. Selected rows (round 1 / round 2 medians):

| Workload | Before wall (ms) | After wall (ms) | Wall change | Before→after RSS (KiB) |
| --- | ---: | ---: | ---: | ---: |
| `original-control` | 32.719 / 35.655 | 9.670 / 8.982 | -70.4% / -74.8% | 9,668→2,500 (-74.1%) |
| `records-1000` | 2.814 / 2.618 | 1.957 / 2.160 | -30.5% / -17.5% | 1,996→1,996 |
| `records-50000` | 33.954 / 36.816 | 9.459 / 9.562 | -72.1% / -74.0% | 9,804→2,644 (-73.0%) |
| `records-250000` | 165.129 / 166.700 | 40.443 / 40.855 | -75.5% / -75.5% | 34,384→7,248 (-78.9%) |
| `integers-50000` | 17.900 / 19.331 | 5.333 / 5.193 | -70.2% / -73.1% | 3,660→2,016 (-44.9%) |
| `long-integers-50000` | 69.553 / 72.806 | 16.208 / 16.597 | -76.7% / -77.2% | 10,188→3,532 (-65.3%) |
| `pieces-524288-64` | 17.151 / 18.810 | 5.671 / 6.078 | -66.9% / -67.7% | 6,092→2,636 (-56.7%) |
| `pieces-4194304-1` | 140.183 / 154.974 | 65.831 / 72.645 | -53.0% / -53.1% | 38,348→9,804 (-74.4%) |
| `pieces-4194304-64` | 132.033 / 140.889 | 35.815 / 39.907 | -72.9% / -71.7% | 38,348→9,800 (-74.4%) |
| `pieces-4194304-4096` | 126.791 / 135.143 | 30.829 / 32.028 | -75.7% / -76.3% | 38,360→9,816 (-74.4%) |

Full original-to-final matrix (round 1 / round 2 medians):

| Case | Before wall (ms) | After wall (ms) | Change | RSS before→after (KiB) |
| --- | ---: | ---: | ---: | ---: |
| records-1000 | 2.814 / 2.618 | 1.957 / 2.160 | -30.5% / -17.5% | 1996→1996 |
| integers-1000 | 2.163 / 2.246 | 1.924 / 1.909 | -11.0% / -15.0% | 1996→1996 |
| records-50000 | 33.954 / 36.816 | 9.459 / 9.562 | -72.1% / -74.0% | 9804/9808→2644 |
| integers-50000 | 17.900 / 19.331 | 5.333 / 5.193 | -70.2% / -73.1% | 3660/3664→2016 |
| records-250000 | 165.129 / 166.700 | 40.443 / 40.855 | -75.5% / -75.5% | 34384/34380→7248 |
| integers-250000 | 102.356 / 108.307 | 21.449 / 21.179 | -79.0% / -80.4% | 17996→4304 |
| long-integers-1000 | 3.933 / 3.627 | 2.507 / 2.277 | -36.3% / -37.2% | 1996→1996 |
| long-integers-50000 | 69.553 / 72.806 | 16.208 / 16.597 | -76.7% / -77.2% | 10188→3532 |
| long-integers-250000 | 380.687 / 416.605 | 76.010 / 82.252 | -80.0% / -80.3% | 67148→11344/11340 |
| pieces-8192-1 | 2.409 / 2.133 | 2.032 / 2.097 | -15.6% / -1.7% | 1996→1996 |
| pieces-8192-5 | 2.437 / 1.937 | 1.733 / 1.845 | -28.9% / -4.7% | 1996→1996 |
| pieces-8192-7 | 2.306 / 2.408 | 2.152 / 2.168 | -6.7% / -10.0% | 1996→1996 |
| pieces-8192-8 | 2.011 / 2.144 | 1.926 / 1.950 | -4.2% / -9.0% | 1996→1996 |
| pieces-8192-9 | 2.580 / 2.377 | 2.134 / 1.847 | -17.3% / -22.3% | 1996→1996 |
| pieces-8192-64 | 2.310 / 2.343 | 2.131 / 1.840 | -7.7% / -21.5% | 1996→1996 |
| pieces-8192-4096 | 2.176 / 2.153 | 2.041 / 2.157 | -6.2% / +0.2% | 1996→1996 |
| pieces-524288-1 | 19.116 / 18.906 | 9.613 / 10.872 | -49.7% / -42.5% | 6096→2636 |
| pieces-524288-5 | 17.922 / 20.145 | 6.312 / 6.814 | -64.8% / -66.2% | 5964/5968→2640/2636 |
| pieces-524288-7 | 17.174 / 18.798 | 6.196 / 7.440 | -63.9% / -60.4% | 5968/5964→2636/2640 |
| pieces-524288-8 | 17.841 / 19.910 | 6.584 / 6.479 | -63.1% / -67.5% | 6092→2636 |
| pieces-524288-9 | 18.385 / 18.796 | 6.064 / 6.483 | -67.0% / -65.5% | 5964→2636 |
| pieces-524288-64 | 17.151 / 18.810 | 5.671 / 6.078 | -66.9% / -67.7% | 6092→2636 |
| pieces-524288-4096 | 18.134 / 20.025 | 5.199 / 5.571 | -71.3% / -72.2% | 6100→2648 |
| pieces-4194304-1 | 140.183 / 154.974 | 65.831 / 72.645 | -53.0% / -53.1% | 38348/38352→9804 |
| pieces-4194304-5 | 131.473 / 144.269 | 41.121 / 46.229 | -68.7% / -68.0% | 38220/38224→9804/9732 |
| pieces-4194304-7 | 128.423 / 136.035 | 38.846 / 39.611 | -69.8% / -70.9% | 38220/38224→9804/9808 |
| pieces-4194304-8 | 129.923 / 142.101 | 39.551 / 41.512 | -69.6% / -70.8% | 38352→9804/9808 |
| pieces-4194304-9 | 127.905 / 139.372 | 38.135 / 41.773 | -70.2% / -70.0% | 38224→9804 |
| pieces-4194304-64 | 132.033 / 140.889 | 35.815 / 39.907 | -72.9% / -71.7% | 38348/38352→9800/9804 |
| pieces-4194304-4096 | 126.791 / 135.143 | 30.829 / 32.028 | -75.7% / -76.3% | 38360/38356→9816/9812 |
| original-control | 32.719 / 35.655 | 9.670 / 8.982 | -70.4% / -74.8% | 9668→2500 |

The untouched C and Rust controls measured 3.664/3.608 ms and 2,264 KiB RSS,
and 3.612/3.006 ms and 2,764/2,712 KiB RSS. C/Rust elapsed-time parity is
therefore still not achieved.

The original-to-final matrix initially recorded three checksum-interval
increases above 3% in both rounds (`integers-50000` +8.9/+4.5%,
`pieces-524288-1` +3.8/+17.4%, `pieces-524288-8` +6.1/+3.9%). An independent
paired repeat of those cases measured +0.9/-1.0%, +2.5/+7.9% and +3.3/+1.8%
respectively, with append and finalization still greatly improved. The
checksum path is unchanged and all absolute differences are below 0.13 ms on
1.0–1.3 ms intervals; these movements are retained as layout/allocator noise
rather than claimed as repeatable regressions.

## Final step: #169 to #170

The full paired matrix below isolates installing the public packed `Builder`
(`D-167`). The old implementation is `f7445995b4a4` (#169); the new one is
`baabc3693c06` (#170). Every output matched before timing.

### Paired wall time

| Case | Before 1 / 2 (ms) | After 1 / 2 (ms) | Change 1 / 2 | C 1 / 2 (ms) | Rust 1 / 2 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| records-1000 | 2.493 / 2.622 | 2.146 / 2.249 | -13.9% / -14.2% | 2.063 / 1.990 | 2.242 / 2.322 |
| integers-1000 | 2.182 / 2.042 | 2.225 / 2.087 | +2.0% / +2.2% | 2.125 / 2.017 | 2.250 / 2.108 |
| records-50000 | 23.803 / 24.625 | 8.845 / 8.550 | -62.8% / -65.3% | 3.706 / 3.813 | 3.502 / 3.484 |
| integers-50000 | 9.260 / 10.340 | 4.946 / 5.185 | -46.6% / -49.9% | 3.200 / 3.507 | 3.128 / 3.199 |
| records-250000 | 108.807 / 107.056 | 39.372 / 38.042 | -63.8% / -64.5% | 11.637 / 11.512 | 8.815 / 8.461 |
| integers-250000 | 52.300 / 50.342 | 19.847 / 19.388 | -62.1% / -61.5% | 8.758 / 8.573 | 7.005 / 6.590 |
| long-integers-1000 | 2.856 / 2.661 | 2.314 / 2.269 | -19.0% / -14.7% | 2.002 / 2.120 | 2.489 / 2.385 |
| long-integers-50000 | 33.511 / 33.461 | 15.200 / 15.230 | -54.6% / -54.5% | 4.742 / 4.676 | 3.896 / 4.105 |
| long-integers-250000 | 195.605 / 192.795 | 71.854 / 71.007 | -63.3% / -63.2% | 16.589 / 16.402 | 11.258 / 10.923 |
| pieces-8192-1 | 2.294 / 2.330 | 2.161 / 2.032 | -5.8% / -12.8% | 2.119 / 1.951 | 2.230 / 2.287 |
| pieces-8192-5 | 2.322 / 2.216 | 2.052 / 2.083 | -11.6% / -6.0% | 2.054 / 1.944 | 2.201 / 2.360 |
| pieces-8192-7 | 2.408 / 2.364 | 2.180 / 1.992 | -9.5% / -15.7% | 2.000 / 2.048 | 2.132 / 2.077 |
| pieces-8192-8 | 2.256 / 2.213 | 1.989 / 2.114 | -11.8% / -4.5% | 1.935 / 2.110 | 2.092 / 2.161 |
| pieces-8192-9 | 2.263 / 2.273 | 2.112 / 2.110 | -6.7% / -7.2% | 2.062 / 2.032 | 2.233 / 2.215 |
| pieces-8192-64 | 2.239 / 2.196 | 2.194 / 2.045 | -2.0% / -6.9% | 2.051 / 1.976 | 2.183 / 2.233 |
| pieces-8192-4096 | 2.261 / 2.396 | 2.020 / 2.075 | -10.7% / -13.4% | 1.777 / 2.111 | 2.093 / 2.313 |
| pieces-524288-1 | 18.456 / 17.956 | 9.526 / 9.302 | -48.4% / -48.2% | 2.734 / 2.697 | 2.947 / 3.173 |
| pieces-524288-5 | 17.987 / 17.667 | 6.491 / 6.157 | -63.9% / -65.1% | 2.864 / 2.942 | 3.012 / 2.819 |
| pieces-524288-7 | 17.435 / 17.656 | 6.254 / 6.907 | -64.1% / -60.9% | 2.524 / 2.708 | 2.923 / 3.217 |
| pieces-524288-8 | 17.111 / 18.596 | 5.855 / 5.855 | -65.8% / -68.5% | 2.649 / 2.830 | 2.801 / 2.839 |
| pieces-524288-9 | 16.980 / 18.201 | 6.075 / 6.046 | -64.2% / -66.8% | 2.494 / 2.709 | 2.737 / 2.996 |
| pieces-524288-64 | 14.922 / 14.815 | 5.752 / 5.405 | -61.5% / -63.5% | 2.542 / 2.295 | 2.853 / 2.799 |
| pieces-524288-4096 | 15.058 / 14.664 | 5.295 / 5.004 | -64.8% / -65.9% | 2.719 / 2.538 | 2.924 / 2.820 |
| pieces-4194304-1 | 137.239 / 136.334 | 62.977 / 62.589 | -54.1% / -54.1% | 7.926 / 7.510 | 8.788 / 8.558 |
| pieces-4194304-5 | 131.232 / 133.618 | 38.995 / 38.943 | -70.3% / -70.9% | 7.838 / 8.167 | 7.935 / 7.710 |
| pieces-4194304-7 | 131.198 / 129.882 | 37.403 / 36.696 | -71.5% / -71.7% | 7.420 / 6.999 | 7.781 / 7.188 |
| pieces-4194304-8 | 130.564 / 129.864 | 36.745 / 35.600 | -71.9% / -72.6% | 6.942 / 6.742 | 7.387 / 7.320 |
| pieces-4194304-9 | 131.271 / 131.927 | 36.138 / 36.478 | -72.5% / -72.3% | 7.288 / 7.315 | 7.559 / 7.356 |
| pieces-4194304-64 | 112.394 / 111.040 | 33.851 / 32.926 | -69.9% / -70.3% | 7.407 / 7.613 | 7.522 / 7.318 |
| pieces-4194304-4096 | 110.157 / 109.116 | 30.531 / 29.424 | -72.3% / -73.0% | 7.211 / 7.116 | 7.611 / 7.838 |
| original-control | 23.613 / 22.909 | 8.528 / 8.551 | -63.9% / -62.7% | 3.419 / 3.599 | 3.287 / 3.205 |

### Paired peak RSS

| Case | Before (KiB) | After (KiB) | Change | C (KiB) | Rust (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| records-1000 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2204 / 2160 |
| integers-1000 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2196 / 2200 |
| records-50000 | 9804 / 9808 | 2640 | -73.1% / -73.1% | 2908 | 3340 / 3352 |
| integers-50000 | 3660 / 3664 | 2016 | -44.9% / -45.0% | 2268 | 2716 / 2712 |
| records-250000 | 34384 / 34380 | 7248 | -78.9% / -78.9% | 7388 | 7956 / 7900 |
| integers-250000 | 17996 / 18000 | 4304 / 4300 | -76.1% / -76.1% | 4572 | 5016 |
| long-integers-1000 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2200 / 2208 |
| long-integers-50000 | 10188 | 3532 | -65.3% / -65.3% | 3804 | 4112 / 4116 |
| long-integers-250000 | 67152 / 67148 | 11340 / 11344 | -83.1% / -83.1% | 11612 | 11868 |
| pieces-8192-1 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2192 / 2196 |
| pieces-8192-5 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2192 / 2200 |
| pieces-8192-7 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2196 |
| pieces-8192-8 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2200 / 2204 |
| pieces-8192-9 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2200 / 2204 |
| pieces-8192-64 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2196 / 2136 |
| pieces-8192-4096 | 1996 | 1996 | +0.0% / +0.0% | 1996 | 2196 / 2136 |
| pieces-524288-1 | 6092 | 2636 | -56.7% / -56.7% | 2520 | 3288 |
| pieces-524288-5 | 5968 / 5964 | 2640 / 2636 | -55.8% / -55.8% | 2520 | 3344 |
| pieces-524288-7 | 5964 / 5968 | 2640 / 2636 | -55.7% / -55.8% | 2520 | 3288 / 3344 |
| pieces-524288-8 | 6096 / 6092 | 2640 / 2636 | -56.7% / -56.7% | 2520 | 3288 |
| pieces-524288-9 | 5964 / 5968 | 2636 | -55.8% / -55.8% | 2520 | 3160 / 3216 |
| pieces-524288-64 | 6092 | 2640 / 2636 | -56.7% / -56.7% | 2520 | 3288 / 3352 |
| pieces-524288-4096 | 6104 | 2648 / 2644 | -56.6% / -56.7% | 2524 | 3288 |
| pieces-4194304-1 | 38348 / 38352 | 9808 / 9804 | -74.4% / -74.4% | 9688 | 10516 / 10456 |
| pieces-4194304-5 | 38224 | 9808 / 9792 | -74.3% / -74.4% | 9684 / 9688 | 10456 / 10512 |
| pieces-4194304-7 | 38220 / 38224 | 9804 | -74.3% / -74.4% | 9688 | 10456 / 10520 |
| pieces-4194304-8 | 38352 / 38348 | 9804 / 9808 | -74.4% / -74.4% | 9688 | 10456 |
| pieces-4194304-9 | 38224 | 9804 | -74.4% / -74.4% | 9688 | 10336 / 10372 |
| pieces-4194304-64 | 38348 | 9804 | -74.4% / -74.4% | 9688 | 10504 / 10456 |
| pieces-4194304-4096 | 38356 / 38360 | 9816 | -74.4% / -74.4% | 9692 | 10516 / 10456 |
| original-control | 9668 | 2500 | -74.1% / -74.1% | 2264 | 2748 / 2756 |

### Paired interval medians (selected)

| Case | App before→after 1 / 2 (ms) | Finalize before→after 1 / 2 (ms) | Checksum before→after 1 / 2 (ms) |
| --- | ---: | ---: | ---: |
| records-1000 | 0.437→0.113 / 0.383→0.138 | 0.017→0.003 / 0.016→0.004 | 0.027→0.024 / 0.024→0.029 |
| integers-1000 | 0.119→0.037 / 0.116→0.043 | 0.005→0.001 / 0.005→0.002 | 0.009→0.008 / 0.011→0.010 |
| records-50000 | 18.867→5.370 / 20.316→5.065 | 1.072→0.272 / 1.046→0.248 | 1.171→1.203 / 1.165→1.204 |
| integers-50000 | 6.396→2.295 / 7.653→2.589 | 0.339→0.151 / 0.310→0.163 | 0.511→0.521 / 0.529→0.580 |
| records-250000 | 92.808→27.575 / 90.179→27.102 | 7.267→1.865 / 7.232→1.763 | 6.671→6.768 / 6.755→6.793 |
| integers-250000 | 43.224→13.700 / 41.150→13.175 | 3.220→0.805 / 2.933→0.723 | 3.118→3.269 / 3.201→3.281 |
| long-integers-50000 | 27.014→10.057 / 26.944→10.097 | 2.056→0.605 / 1.937→0.572 | 2.184→2.297 / 2.247→2.308 |
| long-integers-250000 | 168.322→54.645 / 165.541→53.670 | 12.769→3.335 / 12.795→3.092 | 11.692→11.839 / 11.632→11.886 |
| pieces-8192-1 | 0.249→0.107 / 0.243→0.136 | 0.009→0.005 / 0.009→0.006 | 0.021→0.020 / 0.020→0.029 |
| pieces-8192-8 | 0.237→0.056 / 0.225→0.051 | 0.009→0.005 / 0.009→0.005 | 0.023→0.022 / 0.020→0.023 |
| pieces-8192-64 | 0.183→0.042 / 0.191→0.043 | 0.009→0.006 / 0.009→0.005 | 0.023→0.023 / 0.025→0.021 |
| pieces-524288-1 | 14.139→5.808 / 13.813→5.596 | 0.957→0.353 / 0.876→0.314 | 1.138→1.145 / 1.158→1.177 |
| pieces-524288-64 | 10.643→2.237 / 10.887→2.183 | 0.925→0.310 / 0.874→0.271 | 1.160→1.118 / 1.134→1.108 |
| pieces-4194304-1 | 114.216→47.904 / 113.370→47.049 | 10.640→2.950 / 10.953→2.856 | 9.607→9.928 / 9.823→9.890 |
| pieces-4194304-8 | 107.328→21.230 / 106.124→20.699 | 10.930→2.799 / 10.934→2.698 | 9.817→9.966 / 9.803→9.719 |
| pieces-4194304-4096 | 87.297→14.801 / 85.663→14.423 | 10.787→2.855 / 10.607→2.595 | 9.770→9.613 / 9.775→9.629 |

### Warm repeated small cases (100 documents per process)

| Case | Wall before→after 1 / 2 (ms) | Change 1 / 2 | Append change 1 / 2 | Finalize change 1 / 2 |
| --- | ---: | ---: | ---: | ---: |
| integers-1000 | 10.134→5.480 / 10.248→5.487 | -45.9% / -46.5% | -63.5% / -63.3% | -68.6% / -68.3% |
| pieces-8192-1 | 22.955→11.665 / 23.276→12.626 | -49.2% / -45.8% | -56.2% / -54.5% | -71.1% / -69.3% |
| pieces-8192-5 | 20.840→8.166 / 21.428→8.114 | -60.8% / -62.1% | -74.5% / -75.2% | -71.0% / -71.3% |
| pieces-8192-7 | 20.793→7.799 / 20.528→7.755 | -62.5% / -62.2% | -76.8% / -77.1% | -71.3% / -70.9% |
| pieces-8192-8 | 20.657→7.467 / 21.189→7.771 | -63.9% / -63.3% | -77.2% / -77.8% | -69.4% / -71.4% |
| pieces-8192-9 | 22.129→7.575 / 22.686→7.688 | -65.8% / -66.1% | -79.3% / -78.8% | -71.4% / -70.0% |
| pieces-8192-64 | 18.832→7.245 / 19.153→7.436 | -61.5% / -61.2% | -77.3% / -78.0% | -70.8% / -72.3% |
| pieces-8192-4096 | 18.250→6.620 / 18.337→6.862 | -63.7% / -62.6% | -81.4% / -81.9% | -69.1% / -70.5% |

Fresh-process wall time in `integers-1000` is the only row that does not
improve: +2.0%/+2.2% (2.18/2.04→2.23/2.09 ms), against 1,996 KiB RSS and a
~1.98 ms empty-process startup median. Its 100-document warm repeat is
-45.9%/-46.5% wall, -63.5%/-63.3% append and -68.6%/-68.3% finalization, so
the fresh-process difference is startup/noise rather than a changed append or
finalization path. `records-50000` checksum and a few other checksum rows move
by a few percent in one round without repeating in both rounds; no append,
finalization or checksum interval regressed above 3% in both rounds. Cold
finalization improves in every diagnostic row in this run, including all 8 KiB
rows (-27.3% to -52.3% across rounds); the earlier 2026-10-28 cold small-row
regression is not reproduced under this toolchain.

The full-suite snapshot on final source agrees with the paired result:
`string-builder` takes 8.3 ms and 2.4 MB RSS, against C's 3.3 ms / 2.2 MB and
Rust's 3.3 ms / 2.7 MB; `hash-map` takes 7.3 ms after the linear rehash fix.
The complete table is in [bench/README.md](README.md).

## Per-step evidence and goal disposition

Each paired run has its own baseline and environment; entries are not additive
and absolute times are not subtracted across reports.

| Step | Paired measurement | Wall result | RSS result | Allocation/call evidence |
| --- | --- | --- | --- | --- |
| #153 baseline | original kernel on pre-#154 source | 17.148 ms median (range 15.246–19.368) | 9,756 KiB | 240,111 Memcheck allocations, 25,381,506 allocated bytes; Callgrind 216,742,938 instruction references |
| #154/#165 bulk copy | paired run, pre-#154 → #165 | no consistent original-control change (+1.0/-0.2/+4.5/-1.8%); long-piece append 7.0–11.4% faster | 9,756 KiB unchanged | no storage/ownership change; per-byte call loop removed only for pieces >8 bytes |
| #155/#166 integer digits | paired run, #165 → #166 | 15.252/15.939 → 13.231/14.197 ms (-13.3%/-10.9%); integer append -38.0%/-35.7% short, -28.2%/-30.2% long | 9,756 KiB unchanged | 240,111→100,113 allocations; 25.38→18.82 MB allocated; digit-list constructions 50,000→1; instruction refs 216.99→164.17M |
| #157–#160/#170 compact storage | #169 → #170 fresh pair; original → final fresh pair | #169→#170: 23.613/22.909 → 8.528/8.551 ms (-63.9%/-62.7%); original→final: 32.719/35.655 → 9.670/8.982 ms (-70.4%/-74.8%) | #169→#170: 9,668→2,500 KiB (-74.1%); original→final: 9,668→2,500 KiB (-74.1%); 4 MiB matrix ≤9,816 KiB | 100,113→100,110 allocations; 18.82→4.14 MB allocated (-78.0%); final Callgrind: 1 list construction, 67,361 pushes, 50,000 pack calls, 1 word-to-String conversion, 538,890 checked String byte calls, 50,030 String constructions, 127,028,620 instruction refs |

Goal disposition from the 2026-10-26 baseline:

- **Cut total heap allocation calls by at least 60% — missed.** The measured
  reduction from 240,111 to 100,110 calls is **58.3%**. The remaining 50,000
  `"item "` literals still allocate two runtime objects each in the record
  loop; this is the `B01` follow-up. Parent #144 stays open.
- **Improve integer-only append by at least 25% — met** in both paired rounds
  (`integers-50000` -38.0%/-35.7%; `long-integers-50000` -28.2%/-30.2%).
- **Improve original-control wall by at least 10% — met** in the #166 paired
  run (-13.3%/-10.9%) and in both fresh final paired runs (-63.9%/-62.7% for
  #169→#170 and -70.4%/-74.8% for original→final).
- **Useful storage of one byte per logical byte plus bounded padding and
  documented geometric spare capacity — met.** `Builder` stores
  `floor(used/8)` full bytes-per-word units in `words: (List u64)` and keeps
  the remaining 0–7 bytes in the scalar `tail`; high unused tail bits are
  zero. List growth keeps the runtime's four-element initial reserve and
  doubling rule. For the 538,890-byte original document the reserve is
  1,048,584 bytes (131,072 words × 8 + 8-byte tail) instead of 8,388,608
  bytes; for 4 MiB it is 4,194,312 instead of 33,554,432 bytes. Capacity
  arithmetic is measured and checked in `bench/builder-storage/2026-10-28.md`
  and implemented in `std/core/builder.slp`.
- **Original RSS at most 5,120 KiB — met:** 2,500 KiB fresh (2,588 KiB in the
  2026-10-28 integration run), against C's 2,264 KiB.
- **4 MiB piece-matrix RSS at most 16,384 KiB — met:** fresh maximum 9,816
  KiB (9,904 KiB in the earlier study), against C's 9,692 KiB.
- **Investigate repeatable median regressions above 3% — investigated.** No
  append/finalization regression above 3% repeats in both rounds. The fresh
  `integers-1000` wall +2.0/+2.2% is below 3% and reverses to -45.9/-46.5% in
  the warm repeat. Isolated checksum movements are bounded and do not repeat
  above 3% in the follow-up run.
- **Checked String reads (#156) — still deferred.** The final Callgrind trace
  assigns the checked reader 16.1% inclusive instruction references; checksum
  is about 1.2 ms against C's 0.06 ms on the 538,890-byte document. This is
  material enough to settle the #156 lowering design, but no compiler change
  is made here.
- **C/Rust elapsed-time parity — not met.** Final original control is
  8.5–9.7 ms against 3.0–3.6 ms for C/Rust; 4 MiB piece rows are 30–66 ms
  against about 7 ms. General narrow collections, one reserve per piece,
  owner-header FFI and zero-copy String finalization remain outside `D-167`.

## Correctness gates and limits

The complete `SLOPIUM_STRICT=1 scripts/verify.sh` gate passed without skips on
the exact tree of `ba1b326` (which differs from `baabc36` only in empty merge
metadata), including cross/object/runtime memory tools, Neovim and Nix. All
five CI jobs passed on the merged `baabc36`. The fresh measurements above
also verified every process exit status and every deterministic output before
timing: 7×5 full-suite cells, 3,720 processes in each full paired matrix,
960 warm-repeat processes, their warmups and 60 startup controls. This report
is documentation-only; it was checked with `git diff --check`,
`scripts/release-check.sh --check` and `scripts/changelog-check.sh`.

Limits: the host load rose during the original-to-final matrix (1-minute load
average 4.05 to 8.00), and CPU frequency/thermal state and unrelated host work
remain
uncontrolled. Absolute times are therefore not comparable across the three
fresh runs or with 2026-10-28; paired ratios within one interleaved run are the
evidence. Valgrind Memcheck/Callgrind attribution comes from the identical
`ba1b326` tree rather than a new trace on `baabc36`; the fresh work re-ran the
throughput and RSS matrices, not the memory tools. AArch64 was not re-run for
this report; the implementation's strict gate covered it functionally through
QEMU, not as native timing evidence. No wall-time threshold is added to CI.
