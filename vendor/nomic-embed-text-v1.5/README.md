# Nomic Embed Text v1.5

Nomic AI published this Q4_K_M GGUF of Nomic Embed Text v1.5. The
vendored file is an unmodified copy from the [pinned upstream revision](https://huggingface.co/nomic-ai/nomic-embed-text-v1.5-GGUF/tree/0188c9bf409793f810680a5a431e7b899c46104c).
The model is licensed under the [Apache License 2.0](LICENSE),
independently of Drill's source code.

| File | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `nomic-embed-text-v1.5.Q4_K_M.gguf` | 84,106,624 | `d4e388894e09cf3816e8b0896d81d265b55e7a9fff9ab03fe8bf4ef5e11295ac` |

Verify the checksum from the repository root.

```sh
cd vendor/nomic-embed-text-v1.5
printf '%s  %s\n' \
  d4e388894e09cf3816e8b0896d81d265b55e7a9fff9ab03fe8bf4ef5e11295ac \
  nomic-embed-text-v1.5.Q4_K_M.gguf | shasum -a 256 -c
```
