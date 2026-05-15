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

This is a variant of `build-splade-onnx.py` that aggressively shrinks the
fp16 conversion's `op_block_list` to just the ML-classifier ops (which
DistilBERT/MLM doesn't use). Goal: push more of the attention math into
fp16 so CoreML EP can claim more nodes for ANE/GPU execution.

Outputs the same file set as the parent script but at the cache dir you
point it at — caller should use a distinct --cache-dir to avoid
clobbering the canonical artifacts.

Usage:
  uv run scripts/build-splade-onnx-minblock.py --cache-dir /tmp/splade-cache-opt3 --force
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

MODEL_ID = "opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill"
DEFAULT_REVISION = "babf71f3c48695e2e53a978208e8aba48335e3c0"

# Minimal block_list: only the traditional ML-classifier ops. None of these
# appear in a DistilBERT graph, so this effectively converts everything
# float32 → float16 except external IO tensors (kept fp32/int64 via
# keep_io_types=True). If ORT rejects the resulting graph, iterate by
# adding suspect ops one at a time and recording which restored a loadable
# graph.
MIN_OP_BLOCK_LIST = [
    "ArrayFeatureExtractor", "Binarizer", "CastMap", "CategoryMapper",
    "DictVectorizer", "FeatureVectorizer", "Imputer", "LabelEncoder",
    "LinearClassifier", "LinearRegressor", "Normalizer", "OneHotEncoder",
    "SVMClassifier", "SVMRegressor", "Scaler", "TreeEnsembleClassifier",
    "TreeEnsembleRegressor", "ZipMap",
]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--cache-dir",
        type=Path,
        default=Path(os.environ.get("TMPDIR", "/tmp")) / "futo-notes-splade-cache-minblock",
        help="Where to cache the built ONNX + tokenizer.",
    )
    ap.add_argument(
        "--revision",
        default=DEFAULT_REVISION,
        help="Hugging Face commit sha to pin against. Overridable via env.",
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

    print(f"Building ONNX from {MODEL_ID}@{args.revision[:12]} [MINBLOCK variant]")
    print()

    import onnx
    from huggingface_hub import snapshot_download
    from optimum.exporters.onnx import main_export
    from onnxconverter_common import float16
    from onnxruntime.quantization import quantize_dynamic, QuantType

    with tempfile.TemporaryDirectory(prefix="splade-onnx-build-") as tmp:
        tmp_dir = Path(tmp)
        src_dir = tmp_dir / "src"
        export_dir = tmp_dir / "export"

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

        print(f"  [3/5] Quantizing to INT8 (dynamic, weight-only)")
        int8_path = export_dir / "model_quantized.onnx"
        quantize_dynamic(
            model_input=str(fp32_path),
            model_output=str(int8_path),
            weight_type=QuantType.QInt8,
        )

        print(f"  [4a/5] Freezing shapes to batch=1, seq=128 for CoreML")
        from onnx.tools import update_model_dims
        fp32_static_path = export_dir / "model_fp32_static.onnx"
        static_model = onnx.load(str(fp32_path))
        update_model_dims.update_inputs_outputs_dims(
            static_model,
            {"input_ids": [1, 128], "attention_mask": [1, 128]},
            {"logits": [1, 128, 30522]},
        )
        onnx.save(static_model, str(fp32_static_path))

        # MINBLOCK conversion. The strategy is:
        #   - Convert ~everything to fp16 so the graph is internally uniform.
        #   - Rely on keep_io_types=True so input_ids/attention_mask stay
        #     int64 and logits stays fp32 for the Rust caller.
        #   - The converter does NOT insert Casts at block-list boundaries
        #     (verified empirically), so the only way an entry on the block
        #     list helps is if every input to that op was already fp32. In
        #     DistilBERT's case Div's left input is a MatMul output that
        #     does get converted to fp16, while Div's right input is a
        #     Constant sqrt(d_k) that stays fp32 — type mismatch.
        #
        #   We fix this by post-processing the converted graph: walk every
        #   node and, for each input whose declared dtype disagrees with
        #   the producer's actual output dtype, splice a Cast in front.
        #   That makes the graph load-clean regardless of what the
        #   block_list does.
        print(f"  [4b/5] Converting to fp16 (for CoreML EP) [minblock]")
        fp16_path = export_dir / "model_fp16.onnx"

        block_list = list(MIN_OP_BLOCK_LIST)
        iter_log: list[dict] = []

        from onnx import helper, TensorProto

        def patch_cast_seams(model):
            """Insert Cast nodes where producer dtype != consumer-input dtype.

            After float16.convert_float_to_float16 runs, some tensors are
            float16 and others stay float32 (block-listed ops, initializers
            for blocked ops, or anything the converter walked past). ORT
            type-checks at load and rejects any op with mixed-type inputs.
            We resolve by inferring shapes+types via onnx.shape_inference,
            then for every node input whose actual dtype differs from what
            that op expects (based on the dominant input dtype), splice a
            Cast. We treat the first float-typed input's dtype as canonical
            and cast the others to match it. Pure int/bool inputs are left
            alone (Equal/Less/Where accept int64 mask + fp16 score in ORT).
            """
            from onnx import shape_inference, numpy_helper

            inferred = shape_inference.infer_shapes(model, check_type=False, strict_mode=False)
            value_dtype: dict[str, int] = {}
            for vi in list(inferred.graph.input) + list(inferred.graph.output) + list(inferred.graph.value_info):
                if vi.type.HasField("tensor_type"):
                    value_dtype[vi.name] = vi.type.tensor_type.elem_type
            for init in inferred.graph.initializer:
                value_dtype[init.name] = init.data_type

            FLOAT_TYPES = {TensorProto.FLOAT, TensorProto.FLOAT16, TensorProto.DOUBLE, TensorProto.BFLOAT16}
            new_nodes = []
            cast_counter = [0]

            def make_cast(src_name: str, target_dtype: int) -> tuple[str, object]:
                cast_counter[0] += 1
                out_name = f"{src_name}_cast{cast_counter[0]}"
                node = helper.make_node(
                    "Cast",
                    inputs=[src_name],
                    outputs=[out_name],
                    to=target_dtype,
                    name=f"InsertedCast_{cast_counter[0]}",
                )
                return out_name, node

            for node in inferred.graph.node:
                # Determine the dominant float dtype this node expects:
                # use the dtype of its first float-typed input.
                float_inputs = [
                    (i, name) for i, name in enumerate(node.input)
                    if name and value_dtype.get(name) in FLOAT_TYPES
                ]
                if len(float_inputs) < 2:
                    new_nodes.append(node)
                    continue

                target_dtype = value_dtype[float_inputs[0][1]]
                # If any other float input disagrees, cast it.
                changed = False
                new_inputs = list(node.input)
                for i, name in float_inputs[1:]:
                    src_dtype = value_dtype[name]
                    if src_dtype != target_dtype:
                        cast_out, cast_node = make_cast(name, target_dtype)
                        new_nodes.append(cast_node)
                        value_dtype[cast_out] = target_dtype
                        new_inputs[i] = cast_out
                        changed = True
                if changed:
                    new_node = helper.make_node(
                        node.op_type,
                        inputs=new_inputs,
                        outputs=list(node.output),
                        name=node.name,
                        domain=node.domain,
                    )
                    new_node.attribute.extend(node.attribute)
                    new_nodes.append(new_node)
                else:
                    new_nodes.append(node)

            del inferred.graph.node[:]
            inferred.graph.node.extend(new_nodes)
            return inferred

        try:
            converted = float16.convert_float_to_float16(
                onnx.load(str(fp32_static_path)),
                keep_io_types=True,
                disable_shape_infer=True,
                op_block_list=block_list,
            )
        except Exception as e:
            iter_log.append({"stage": "convert", "error": str(e)})
            print(f"    convert FAILED: {e}")
            (cache_dir / "block_list_iter.json").write_text(json.dumps(
                {"attempts": iter_log}, indent=2
            ))
            return 2

        # First, try the raw output to see whether it loads (it almost
        # certainly won't — we know there's a Div seam).
        raw_path = export_dir / "model_fp16_raw.onnx"
        onnx.save(converted, str(raw_path))

        fp16_model = None
        success_block_list: list[str] | None = None
        load_error = None

        import onnxruntime as ort

        try:
            _ = ort.InferenceSession(str(raw_path), ort.SessionOptions(), providers=["CPUExecutionProvider"])
            iter_log.append({"stage": "raw_load", "ok": True})
            print(f"    raw load OK (no seam patching needed)")
            fp16_model = converted
            success_block_list = block_list
        except Exception as e:
            iter_log.append({"stage": "raw_load", "error": str(e)[:300]})
            print(f"    raw load FAILED: {str(e)[:200]}")

        if fp16_model is None:
            # Patch type-mismatch seams by splicing Cast nodes.
            print(f"    patching Cast seams")
            patched = patch_cast_seams(converted)
            patched_path = export_dir / "model_fp16_patched.onnx"
            onnx.save(patched, str(patched_path))
            try:
                _ = ort.InferenceSession(str(patched_path), ort.SessionOptions(), providers=["CPUExecutionProvider"])
                iter_log.append({"stage": "patched_load", "ok": True})
                print(f"    patched load OK")
                fp16_model = patched
                success_block_list = block_list
                onnx.save(patched, str(fp16_path))
            except Exception as e:
                iter_log.append({"stage": "patched_load", "error": str(e)[:300]})
                load_error = str(e)
                print(f"    patched load FAILED: {str(e)[:300]}")
        else:
            onnx.save(converted, str(fp16_path))

        (cache_dir / "block_list_iter.json").write_text(json.dumps({
            "attempts": iter_log,
            "final_block_list": success_block_list,
        }, indent=2))

        if fp16_model is None:
            print(f"ERROR: fp16 conversion + seam patching failed; last error: {load_error}", file=sys.stderr)
            return 2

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
    print(f"  splade-model-fp32-static.onnx  {sz_fp32_st:.1f} MiB (fp32 seq=128)")
    print(f"  splade-model-fp16.onnx         {sz_fp16:.1f} MiB (fp16 seq=128)")
    print(f"  splade-tokenizer.json          {sz_tok:.1f} KiB")
    print(f"  revision                {args.revision}")
    print(f"  final fp16 block_list   {success_block_list}")
    print()
    print("Done.")
    return 0


def atomic_copy(src: Path, dst: Path) -> None:
    tmp = dst.with_suffix(dst.suffix + ".tmp")
    shutil.copyfile(src, tmp)
    os.replace(tmp, dst)


if __name__ == "__main__":
    sys.exit(main())
