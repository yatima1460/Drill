# Local filename embedding benchmark

The experiment uses Drill at `81fcff9aae0f8a68ccce467fb16fce1f165f291d` and the installed Nomic Embed Text v1.5 Q4_K_M model through llama.cpp. It ran offline on an Apple M6 Mac with 12 logical CPUs and Drill’s default 12 search workers. The model received synthetic basenames and queries over a private loopback connection.

## Primary fixture

The fixture contains 128 curated and 1,000 generated files, with 21 development queries and 21 separate holdout queries. The hybrid threshold of 0.55 came from the development split. Each query ran five times in shuffled order after warmup. Recall@5 averages the fraction of labeled files found in the first five results over the 18 held-out queries with an answer. The false-result column covers the other three.

| Method | Holdout recall@5 | Top result correct | False results | Warm final p50 / p95 |
| --- | ---: | ---: | ---: | ---: |
| Drill | 50% | 50% | 0 / 3 | 0.76 / 1.06 ms |
| Rerank Drill matches | 50% | 50% | 0 / 3 | 0.82 / 11.81 ms |
| Embedding search | 89% | 72% | 3 / 3 | 19.39 / 24.63 ms |
| Hybrid search | 83% | 72% | 3 / 3 | 18.45 / 23.24 ms |

Drill delivered the first relevant streamed result in a median of 0.64 ms among the nine held-out queries where it found one. The hybrid preserved Drill’s order for exact and explicit syntax queries. Embedding search found the expected files for five of six paraphrases. For example, “March power bill” retrieved `Electricity_Statement_2026-03.pdf`. The hybrid missed that result at the calibrated threshold. For the nonexistent boarding pass dated May 14, both methods suggested a pass dated May 4.

A separate native control added `fuzzy:` to the same typo, paraphrase, and no-answer queries. It found the intended file for all three held-out typos with a median completion time of 1.15 ms. It recovered zero of the six paraphrases and returned one wrong-date result on the three no-answer queries. Embedding search recovered two of the three typos in the top five.

## Ambiguous filename fixture

An independently authored supplement contains 55 curated and 1,000 generated files. Its 12 holdout queries each matched two or three filenames in Drill. All labeled files already appeared in the first five. Across five repeats, embedding reranking moved the intended file to first for 12 of 12 queries, up from 6 of 12 for Drill. Mean reciprocal rank rose from 0.74 to 1.00, and median final latency rose from 0.67 ms to 7.36 ms. A post-hoc stable sort by basename length also scored 12 of 12. Each intended basename was shortest or tied for shortest among its candidates, so this fixture favored the simple heuristic.

## Scaling and resource use

| Synthetic files | Initial vector build | Packed vectors | Drill p50 | Embedding p50 | Hybrid p50 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,128 | 5.96 s | 3.30 MiB | 0.76 ms | 19.39 ms | 18.45 ms |
| 4,128 | 23.77 s | 12.09 MiB | 1.70 ms | 62.04 ms | 61.40 ms |

The larger run used the same labeled queries and three repeats. Embedding recall@5 fell to 78%, and hybrid recall remained at 83%. The model file is 80.2 MiB. Fresh server startup took 119 ms in the primary run, and sampled server RSS was 187–192 MiB. Packed-vector size counts float32 payloads. RSS samples cover the model server process.

Native timings begin at `Search::start` over the fixture root. Final estimates add measured serial components, including loopback HTTP, normalization, and Python cosine scoring where used. Vector build timing starts after the corpus files exist and the model is healthy. Query timings use the warm filesystem fixture and an already built index.

Embeddings showed their clearest benefit on paraphrases. An optional semantic mode would let users trade query and indexing time for those results. Both semantic methods can suggest a plausible file with the wrong date or identifier.

## Reproduce

From the experiment worktree, use the pinned toolchain and committed lockfile. The runner accepts `--server` and `--model` for alternative paths to the same installed runtime and model.

```sh
cargo build --release --locked -p drill-core --example embedding_baseline
python3 scripts/test-bench-file-embeddings.py
python3 scripts/bench-file-embeddings.py \
  --baseline target/release/examples/embedding_baseline \
  --background-count 1000 --repeats 5 --output /tmp/drill-embeddings-primary.json
python3 scripts/bench-file-embeddings.py \
  --baseline target/release/examples/embedding_baseline \
  --background-count 4000 --repeats 3 --output /tmp/drill-embeddings-scale.json
python3 scripts/bench-file-embeddings.py \
  --baseline target/release/examples/embedding_baseline \
  --corpus experiments/file-embeddings/rerank-corpus.txt \
  --queries experiments/file-embeddings/rerank-queries.tsv \
  --background-count 1000 --repeats 5 --output /tmp/drill-embeddings-rerank.json
```
