#!/usr/bin/env -S uv run --quiet
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "optimum[onnxruntime]>=1.23",
#   "transformers>=4.45",
#   "torch>=2.4",
#   "huggingface-hub>=0.24",
#   "onnx>=1.16",
#   "onnxruntime>=1.18",
#   "onnxconverter-common>=1.14",
# ]
# ///
"""
Build the SPLADE doc-encoder ONNX from the canonical Apache 2.0 source.

This is the **ORT-converter** variant of `build-splade-onnx.py`. It uses
`onnxruntime.transformers.float16.convert_float_to_float16` (ORT's
transformer-tooling float16 utility, purpose-built for BERT-family graphs)
instead of `onnxconverter_common.float16.convert_float_to_float16`. The
ORT converter is supposed to correctly insert boundary Cast nodes between
fp16 and fp32 ops, so we should be able to leave Div/Sqrt/Where/Equal in
fp16 (or block them, and still get a graph ORT can load).

Source: huggingface.co/opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill
License: Apache 2.0

Usage:
  uv run scripts/build-splade-onnx-ort.py --cache-dir /tmp/splade-cache-opt2 --force
"""

from __future__ import annotations

import argparse
import os
import shutil
import sys
import tempfile
from pathlib import Path

MODEL_ID = "opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill"
DEFAULT_REVISION = "babf71f3c48695e2e53a978208e8aba48335e3c0"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--cache-dir",
        type=Path,
        default=Path(os.environ.get("TMPDIR", "/tmp")) / "futo-notes-splade-cache",
        help="Where to cache the built ONNX + tokenizer.",
    )
    ap.add_argument(
        "--revision",
        default=DEFAULT_REVISION,
        help="Hugging Face commit sha to pin against.",
    )
    ap.add_argument("--force", action="store_true", help="Rebuild even if cached.")
    args = ap.parse_args()

    cache_dir: Path = args.cache_dir
    cache_dir.mkdir(parents=True, exist_ok=True)
    out_model = cache_dir / "splade-model.onnx"
    out_model_fp32 = cache_dir / "splade-model-fp32.onnx"
    out_model_fp32_static = cache_dir / "splade-model-fp32-static.onnx"
    out_model_fp16 = cache_dir / "splade-model-fp16.onnx"
    out_tokenizer = cache_dir / "splade-tokenizer.json"
    revision_marker = cache_dir / "revision.txt"

    cached_rev = revision_marker.read_text().strip() if revision_marker.exists() else None
    if (
        not args.force
        and out_model.exists()
        and out_model_fp32.exists()
        and out_model_fp16.exists()
        and out_tokenizer.exists()
        and cached_rev == args.revision
    ):
        print(f"cache hit @ {args.revision[:12]} → {out_model}")
        return 0

    print(f"Building ONNX from {MODEL_ID}@{args.revision[:12]}  [ORT fp16 converter]")
    print()

    # Late imports so `--help` works without the heavy deps installed yet.
    import onnx
    from huggingface_hub import snapshot_download
    from optimum.exporters.onnx import main_export
    from onnxruntime.transformers.float16 import convert_float_to_float16
    from onnxruntime.quantization import quantize_dynamic, QuantType

    with tempfile.TemporaryDirectory(prefix="splade-onnx-build-") as tmp:
        tmp_dir = Path(tmp)
        src_dir = tmp_dir / "src"
        export_dir = tmp_dir / "export"

        # 1. Download just the doc-encoder pieces we need.
        print(f"  [1/5] Downloading {MODEL_ID} weights → {src_dir.name}/")
        snapshot_download(
            repo_id=MODEL_ID,
            revision=args.revision,
            local_dir=src_dir,
            allow_patterns=[
                "config.json",
                "tokenizer.json",
                "tokenizer_config.json",
                "special_tokens_map.json",
                "vocab.txt",
                "model.safetensors",
            ],
        )

        # 2. Export to ONNX with the MLM head.
        print(f"  [2/5] Exporting to ONNX (fp32) → {export_dir.name}/")
        main_export(
            model_name_or_path=str(src_dir),
            output=export_dir,
            task="fill-mask",
            opset=18,
            no_post_process=True,
        )
        fp32_path = export_dir / "model.onnx"
        if not fp32_path.exists():
            print(f"ERROR: expected {fp32_path} after export", file=sys.stderr)
            return 1

        # 3. INT8 dynamic quantization (kept for parity with the original
        #    script — orchestrator/Rust still expects splade-model.onnx).
        print(f"  [3/5] Quantizing to INT8 (dynamic, weight-only)")
        int8_path = export_dir / "model_quantized.onnx"
        quantize_dynamic(
            model_input=str(fp32_path),
            model_output=str(int8_path),
            weight_type=QuantType.QInt8,
        )

        # 4a. Fixed-shape variant (batch=1, seq=128) for CoreML.
        print(f"  [4a/5] Freezing shapes to batch=1, seq=128 for CoreML")
        from onnx.tools import update_model_dims
        fp32_static_path = export_dir / "model_fp32_static.onnx"
        static_model = onnx.load(str(fp32_path))
        update_model_dims.update_inputs_outputs_dims(
            static_model,
            {"input_ids": [1, 128], "attention_mask": [1, 128]},
            {"logits": [1, 128, 30522]},
        )
        # Persist the static model so the converter can re-run shape inference
        # on a stable on-disk graph.
        onnx.save(static_model, str(fp32_static_path))

        # 4b. fp16 conversion using ORT's transformer-tooling converter.
        #
        # ORT's converter is purpose-built for BERT-family models and
        # inserts boundary Cast nodes at fp16 <-> fp32 transitions on its
        # own. We pass the *default* op_block_list (no extra Div/Sqrt/Where
        # blocks) so attention math runs in fp16 too — the converter will
        # bridge any remaining boundaries with Casts.
        #
        # `keep_io_types=True` is critical: our Rust callers in
        # `apps/tauri/src-tauri/src/search/` feed int64 input_ids /
        # attention_mask and read fp32 logits.
        print(f"  [4b/5] Converting to fp16 (ORT transformers converter)")
        fp16_path = export_dir / "model_fp16.onnx"
        # Re-load fresh from disk so shape inference works cleanly.
        static_model_for_fp16 = onnx.load(str(fp32_static_path))
        fp16_model = convert_float_to_float16(
            static_model_for_fp16,
            keep_io_types=True,
            disable_shape_infer=False,
            # Use the converter's default op_block_list. The ORT default
            # already excludes the ML-only ops (TreeEnsemble, ZipMap, etc.)
            # and high-precision-sensitive ops (Range, CumSum, TopK,
            # Min/Max). It does NOT block Div/Sqrt/Where/Equal — the
            # converter handles those with Cast nodes at the boundaries.
            op_block_list=None,
            # Convert all float initializers to fp16 (smaller graph, ANE
            # likes uniform precision in weights).
            force_fp16_initializers=True,
        )
        onnx.save(fp16_model, str(fp16_path))

        # 5. Stage into the cache atomically.
        print(f"  [5/5] Staging into cache → {cache_dir}/")
        atomic_copy(int8_path, out_model)
        atomic_copy(fp32_path, out_model_fp32)
        atomic_copy(fp32_static_path, out_model_fp32_static)
        atomic_copy(fp16_path, out_model_fp16)
        atomic_copy(src_dir / "tokenizer.json", out_tokenizer)
        revision_marker.write_text(args.revision + "\n")

    sz_model = out_model.stat().st_size / 1024 / 1024
    sz_fp32 = out_model_fp32.stat().st_size / 1024 / 1024
    sz_fp32_st = out_model_fp32_static.stat().st_size / 1024 / 1024
    sz_fp16 = out_model_fp16.stat().st_size / 1024 / 1024
    sz_tok = out_tokenizer.stat().st_size / 1024
    print()
    print(f"  splade-model.onnx              {sz_model:.1f} MiB (int8 dynamic)")
    print(f"  splade-model-fp32.onnx         {sz_fp32:.1f} MiB (fp32 dynamic)")
    print(f"  splade-model-fp32-static.onnx  {sz_fp32_st:.1f} MiB (fp32 batch=1 seq=128)")
    print(f"  splade-model-fp16.onnx         {sz_fp16:.1f} MiB (fp16 batch=1 seq=128 — ORT converter)")
    print(f"  splade-tokenizer.json          {sz_tok:.1f} KiB")
    print(f"  revision                {args.revision}")
    print()
    print("Done.")
    return 0


def atomic_copy(src: Path, dst: Path) -> None:
    tmp = dst.with_suffix(dst.suffix + ".tmp")
    shutil.copyfile(src, tmp)
    os.replace(tmp, dst)


if __name__ == "__main__":
    sys.exit(main())
