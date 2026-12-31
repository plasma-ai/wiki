# Benchmark checks

**Harness 6.4.0-alpha.1 · January 1, 2027**

The benchmark harness passed all 24 engineering checks on the
[tested source tree](https://github.com/plasma-ai/wiki/tree/1f3e5252eede02e65b1ec9a2ed302d88e8d2e0aa).
The [release manifest](release.json) records the source and suite fingerprints.
The harness runs separately from the wiki CLI.

The run covered 246 adapter tests, 51 telemetry tests and 71 additional
integration replays. Each gate requires every assigned test to pass. A single
test can exercise multiple gates. Missing cases, skips and failed setup or
teardown prevent clearance.

## Check index

### Shared retrieval

| Gate | Cases | Contract                                            |
| ---- | ----: | --------------------------------------------------- |
| A1   |    10 | Session and revision ordering                       |
| A2   |    19 | As-of time and sequence cutoffs                     |
| A3   |     3 | Preservation of distinct evidence during compaction |
| A4   |    24 | Session identity and trace integrity                |

### PersonaMem v2

| Gate | Cases | Contract                                                   |
| ---- | ----: | ---------------------------------------------------------- |
| B1   |    20 | Authorization of PersonaMem withdrawals                    |
| B2   |    29 | Removal of withdrawn facts from final reader prompts       |
| B3   |    11 | Speaker attribution and user-only input                    |
| B4   |    35 | Support for profile claims in the original speaker’s words |
| B5   |     7 | Persona, split and cache isolation                         |
| B6   |     6 | Cost accounting across failed calls and retries            |
| B7   |     3 | Recovery of verified profiles and unresolved directives    |

### Derived memory

| Gate | Cases | Contract                                                 |
| ---- | ----: | -------------------------------------------------------- |
| C1   |    28 | Support for extracted claims, speaker, date and polarity |
| C2   |     7 | Immutable revisions and recovery after indexing failure  |
| C3   |    22 | Authorization and exact targeting of retractions         |
| C4   |    17 | Removal of withdrawn facts from derived pages and search |
| C5   |     5 | Reader budget and preservation of substantive evidence   |
| C6   |     4 | Extractor billing and retry limits                       |
| C7   |     5 | Ownership and atomic publication of the generated files  |

### LongMemEval-V2

| Gate | Cases | Contract                                                   |
| ---- | ----: | ---------------------------------------------------------- |
| D1   |    25 | Verified action outcomes and state changes                 |
| D2   |    25 | Credential removal and preservation of distinct URL routes |
| D3   |    26 | Complete and correctly scoped interface inventories        |
| D4   |    10 | Evidence packing, character counts and trace accuracy      |
| D5   |     9 | CLI errors, result validation and snapshot identity        |
| D6   |     2 | Reproduction of the frozen R4.3 control                    |

## Interpreting the results

The stock retrieval replay compared exact reader contexts, ordered retrieval
paths and session files on 400 BEAM-100K questions and 200 BEAM-10M questions.
Both arms used the same CLI. All 600 contexts matched and the candidate retained
every baseline hit. Only the generated index’s creation and update times were
normalized.

The regression suite tests engineering behavior. Answer accuracy and leaderboard
position require separate scored runs. Compare identical question cohorts and
report paired wins, losses and ties alongside aggregate scores. Keep changes to
context, truncation and timing visible.
