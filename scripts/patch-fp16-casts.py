#!/usr/bin/env -S uv run --quiet
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "onnx>=1.16",
# ]
# ///
"""Patch fp16/fp32 boundary mismatches in an ONNX graph by inserting Cast nodes.

The bundled SPLADE fp16 export (`scripts/build-splade-onnx.py`) uses
`onnxconverter-common.float16.convert_float_to_float16` with an `op_block_list`
to keep Div / Sqrt / Where / Equal / etc. in fp32. The converter is supposed to
insert Cast nodes at every fp16 ↔ fp32 boundary so types line up — but for the
distilbert attention block it does not. Result: ORT rejects the model at load
with errors like:

    Type Error: Type parameter (T) of Optype (Div) bound to different types
      (tensor(float16) and tensor(float)) in node (.../attention/Div)

This script walks the graph and, for every node whose numeric inputs disagree
on float type, splices in a Cast so all inputs share one type. Heuristic for
"target" type: prefer the float type that already matches the node's *output*
type (post shape-inference) — that tells us whether the converter intended this
node to stay fp32 (block_list) or be fp16. Falls back to input[0]'s type when
output type is unknown.

This is option (1) in the SPLADE Neural Engine recovery plan. Lowest-risk:
no retraining, no re-export — just graph surgery on the ~181 MiB file we ship.

Usage:
  uv run scripts/patch-fp16-casts.py <input.onnx> <output.onnx>
"""

from __future__ import annotations

import sys
from pathlib import Path

import onnx
from onnx import TensorProto, helper, shape_inference


# Ops where ALL numeric inputs must share the same float type.
ELEMENTWISE_BINARY = {
    "Div", "Mul", "Add", "Sub", "Pow", "Min", "Max", "Mod", "PRelu",
}
# Comparison ops: numeric inputs share type, output is bool.
COMPARISON = {
    "Less", "Greater", "Equal", "LessOrEqual", "GreaterOrEqual",
}
# Where(cond, x, y): cond is bool, x and y must share type.
SELECT = {"Where"}
# Unary float ops where output type == input type (we trust shape inference).
UNARY_FLOAT = {
    "Softmax", "Erf", "Sqrt", "Exp", "Log", "Sigmoid", "Tanh", "Relu",
    "LeakyRelu", "Elu", "Selu", "Floor", "Ceil", "Reciprocal", "Neg",
    "Abs",
}

FLOAT_TYPES = {TensorProto.FLOAT, TensorProto.FLOAT16, TensorProto.DOUBLE}


def _type_name(t: int) -> str:
    return TensorProto.DataType.Name(t) if t else "UNKNOWN"


def build_type_map(model: onnx.ModelProto) -> dict[str, int]:
    """Return tensor_name -> elem_type for every typed tensor we can identify."""
    type_map: dict[str, int] = {}
    g = model.graph
    for init in g.initializer:
        type_map[init.name] = init.data_type
    for vi in list(g.input) + list(g.value_info) + list(g.output):
        if vi.type.HasField("tensor_type"):
            tt = vi.type.tensor_type.elem_type
            if tt:
                type_map[vi.name] = tt
    return type_map


def pick_target(node: onnx.NodeProto, input_types: list[int | None],
                type_map: dict[str, int]) -> int:
    """Choose which float type all this node's numeric inputs should be cast to."""
    out_type = type_map.get(node.output[0]) if node.output else None
    if out_type in FLOAT_TYPES:
        return out_type
    for t in input_types:
        if t in FLOAT_TYPES:
            return t
    # Pure fallback — should not happen for float ops we're handling.
    return TensorProto.FLOAT


def patch(input_path: Path, output_path: Path) -> int:
    print(f"loading {input_path}")
    model = onnx.load(str(input_path))

    print("running shape inference …")
    inferred = shape_inference.infer_shapes(model, check_type=False, strict_mode=False)

    type_map = build_type_map(inferred)
    print(f"  {len(inferred.graph.node)} nodes / {len(type_map)} typed tensors")

    new_nodes: list[onnx.NodeProto] = []
    cast_idx = 0
    cast_summary: dict[tuple[str, str], int] = {}  # (from, to) -> count

    def make_cast(src: str, target: int) -> tuple[str, onnx.NodeProto]:
        nonlocal cast_idx
        cast_idx += 1
        dst = f"{src}__cast_to_{_type_name(target)}_{cast_idx}"
        node = helper.make_node(
            "Cast", inputs=[src], outputs=[dst],
            name=f"Cast_fix_{cast_idx}", to=target,
        )
        return dst, node

    def maybe_cast_input(node: onnx.NodeProto, idx: int, target: int) -> None:
        """If node.input[idx] doesn't match target, insert a Cast and rewire."""
        nonlocal cast_summary
        if idx >= len(node.input):
            return
        cur = type_map.get(node.input[idx])
        if cur not in FLOAT_TYPES or cur == target:
            return
        src = node.input[idx]
        dst, cnode = make_cast(src, target)
        new_nodes.append(cnode)
        node.input[idx] = dst
        type_map[dst] = target
        key = (_type_name(cur), _type_name(target))
        cast_summary[key] = cast_summary.get(key, 0) + 1

    for node in inferred.graph.node:
        op = node.op_type
        in_types = [type_map.get(name) for name in node.input]

        if op in ELEMENTWISE_BINARY or op in COMPARISON:
            float_in = [t for t in in_types if t in FLOAT_TYPES]
            if len(set(float_in)) > 1:
                target = pick_target(node, in_types, type_map)
                for i, t in enumerate(in_types):
                    if t in FLOAT_TYPES and t != target:
                        maybe_cast_input(node, i, target)

        elif op in SELECT:
            # condition(bool), x, y — x and y must agree
            t_x = type_map.get(node.input[1]) if len(node.input) > 1 else None
            t_y = type_map.get(node.input[2]) if len(node.input) > 2 else None
            if t_x in FLOAT_TYPES and t_y in FLOAT_TYPES and t_x != t_y:
                target = pick_target(node, [t_x, t_y], type_map)
                if t_x != target:
                    maybe_cast_input(node, 1, target)
                if t_y != target:
                    maybe_cast_input(node, 2, target)

        elif op in UNARY_FLOAT:
            t_in = type_map.get(node.input[0]) if node.input else None
            t_out = type_map.get(node.output[0]) if node.output else None
            if (t_in in FLOAT_TYPES and t_out in FLOAT_TYPES and t_in != t_out):
                maybe_cast_input(node, 0, t_out)

        # Propagate output type forward for downstream nodes. Default: assume
        # output matches input[0] for type-preserving ops; trust shape inference
        # for everything else.
        if node.output:
            for out in node.output:
                if out not in type_map:
                    # Best-effort: same as primary input for most cases.
                    if in_types and in_types[0] is not None:
                        type_map[out] = in_types[0]

        new_nodes.append(node)

    print(f"inserted {cast_idx} Cast nodes")
    for (a, b), n in sorted(cast_summary.items()):
        print(f"  {a} → {b}: {n}")

    new_graph = helper.make_graph(
        new_nodes,
        inferred.graph.name,
        inferred.graph.input,
        inferred.graph.output,
        inferred.graph.initializer,
        value_info=inferred.graph.value_info,
    )

    new_model = helper.make_model(
        new_graph,
        producer_name="futo-fp16-cast-patch",
        opset_imports=list(inferred.opset_import),
    )
    new_model.ir_version = inferred.ir_version

    # Don't crash on a soft check, but report.
    try:
        onnx.checker.check_model(new_model, full_check=False)
        print("checker.check_model: OK")
    except Exception as e:
        print(f"checker.check_model: {e}")

    onnx.save(new_model, str(output_path))
    sz = output_path.stat().st_size / 1024 / 1024
    print(f"saved {output_path} ({sz:.1f} MiB)")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        print("usage: patch-fp16-casts.py <input.onnx> <output.onnx>", file=sys.stderr)
        sys.exit(2)
    sys.exit(patch(Path(sys.argv[1]), Path(sys.argv[2])))
