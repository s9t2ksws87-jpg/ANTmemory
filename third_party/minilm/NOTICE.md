# all-MiniLM-L6-v2 (English search model)

ANTmemory uses this model for semantic search when the language is set to English (`runtime/settings.json` `"lang": "en"`).

- Model: [sentence-transformers/all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2), declared license Apache-2.0 (model card metadata, revision 1110a243fdf4706b3f48f1d95db1a4f5529b4d41 at the time of packaging).
- ONNX export: [Xenova/all-MiniLM-L6-v2](https://huggingface.co/Xenova/all-MiniLM-L6-v2), revision 751bff37182d3f1213fa05d7196b954e230abad9, declared license Apache-2.0, base model sentence-transformers/all-MiniLM-L6-v2.
- Files: `onnx/model.onnx` (FP32, 90,387,606 bytes) and `tokenizer.json` (711,661 bytes), unchanged. Sources and SHA-256 values are pinned in `assets.lock.json`.
- The Apache License 2.0 text is in [LICENSE.txt](LICENSE.txt).

ANTmemory runs the model locally with masked mean pooling and L2 normalization (no query/document prefixes, up to 512 tokens). No text leaves the machine.
