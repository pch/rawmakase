#!/usr/bin/env python3
"""Reproducibly builds the `span-x2-ch48` model pack for RAWmakase AI Upscale.

    python3 scripts/models/export_span_x2.py OUT_DIR [--checkpoint PATH]

Requires: `torch`, `onnx`, and `spandrel`.

Downloads the pinned official `2x-spanx2-ch48.pth` PyTorch checkpoint (unless
`--checkpoint` points to a local copy), verifies its SHA-256 digest, exports a
static `512x512 -> 1024x1024` opset-17 ONNX graph (`model_x2.onnx`) with input
`input` and output `output`, and writes `LICENSE` (Apache-2.0), `NOTICE`, and
`MODEL_CARD.md` into `OUT_DIR`, printing each file's exact byte size and SHA-256.
"""
import argparse
import hashlib
import sys
import urllib.request
from pathlib import Path

CHECKPOINT_NAME = "2x-spanx2-ch48.pth"
CHECKPOINT_URL = (
    "https://objectstorage.us-phoenix-1.oraclecloud.com/n/ax6ygfvpvzka/"
    "b/open-modeldb-files/o/2x-spanx2-ch48.pth"
)
CHECKPOINT_BYTES = 8_942_586
CHECKPOINT_SHA256 = (
    "0b20caeea7af5507ec3bdc63ff5a141a28506279d2cfec909c417ecb308d3f93"
)

APACHE_2_URL = "https://www.apache.org/licenses/LICENSE-2.0.txt"
APACHE_2_BYTES = 11_358
APACHE_2_SHA256 = (
    "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"
)

TILE = 512
OPSET = 17

CREDIT = (
    "AI Upscale uses SPAN (Swift Parameter-free Attention Network, spanx2_ch48) "
    "by Cheng Wan, Hongyuan Yu, Zhiqi Li, Yihang Chen, Yajun Zou, Yuqing Liu, "
    "Xuanwu Yin, and Kunlong Zuo, licensed under the Apache License 2.0 "
    "(https://www.apache.org/licenses/LICENSE-2.0). Source: "
    "https://github.com/hongyuanyu/SPAN. Paper: Cheng Wan et al., Swift "
    "Parameter-free Attention Network for Efficient Super-Resolution, CVPR "
    "Workshops (NTIRE 2024), arXiv:2311.12770 (https://arxiv.org/abs/2311.12770). "
    "Converted by RAWmakase from the original PyTorch checkpoint "
    "(2x-spanx2-ch48.pth) to static 512x512 ONNX; the weights are unchanged. "
    "Provided as is, without warranties. RAWmakase is not endorsed by the authors."
)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download_verified(url: str, dst: Path, expected_bytes: int, expected_sha: str) -> None:
    if dst.is_file():
        actual_bytes = dst.stat().st_size
        actual_sha = sha256_file(dst)
        if actual_bytes != expected_bytes or actual_sha != expected_sha:
            raise RuntimeError(
                f"{dst.name} verification failed: got {actual_bytes} bytes ({actual_sha}), "
                f"expected {expected_bytes} bytes ({expected_sha})"
            )
        return

    print(f"Downloading {url} -> {dst}", file=sys.stderr)
    part = dst.with_name(f"{dst.name}.part")
    try:
        urllib.request.urlretrieve(url, part)
        actual_bytes = part.stat().st_size
        actual_sha = sha256_file(part)
        if actual_bytes != expected_bytes or actual_sha != expected_sha:
            raise RuntimeError(
                f"{dst.name} verification failed: got {actual_bytes} bytes ({actual_sha}), "
                f"expected {expected_bytes} bytes ({expected_sha})"
            )
        part.replace(dst)
    except BaseException:
        part.unlink(missing_ok=True)
        raise


def export_onnx(checkpoint: Path, out_onnx: Path) -> None:
    import onnx
    import spandrel
    import torch

    descriptor = spandrel.ModelLoader().load_from_file(checkpoint)
    model = descriptor.model.eval().cpu()
    dummy = torch.zeros(1, 3, TILE, TILE, dtype=torch.float32)
    torch.onnx.export(
        model,
        (dummy,),
        str(out_onnx),
        dynamo=False,
        opset_version=OPSET,
        input_names=["input"],
        output_names=["output"],
        do_constant_folding=True,
    )
    graph = onnx.load(str(out_onnx))
    onnx.checker.check_model(graph)
    in_shape = [d.dim_value for d in graph.graph.input[0].type.tensor_type.shape.dim]
    out_shape = [d.dim_value for d in graph.graph.output[0].type.tensor_type.shape.dim]
    if in_shape != [1, 3, TILE, TILE] or out_shape != [1, 3, 2 * TILE, 2 * TILE]:
        raise RuntimeError(f"unexpected ONNX shapes: {in_shape} -> {out_shape}")


def render_model_card(onnx_bytes: int, onnx_sha: str, notice_bytes: int, notice_sha: str) -> str:
    return f"""# SPAN 2x (spanx2_ch48), ONNX, for RAWmakase AI Upscale

AI Upscale in [RAWmakase](https://github.com/pch/rawmakase) uses this model to upscale
a RAW or rendered photo by 2x before geometry and tone, on the user's computer.

## Origin

- Model: SPAN 2x (`spanx2_ch48`, 48 feature channels) by **Cheng Wan, Hongyuan Yu,
  Zhiqi Li, Yihang Chen, Yajun Zou, Yuqing Liu, Xuanwu Yin, and Kunlong Zuo**, from
  [hongyuanyu/SPAN](https://github.com/hongyuanyu/SPAN) (CVPRW / NTIRE 2024 Efficient
  Super-Resolution winner).
- Checkpoint: `{CHECKPOINT_NAME}`, {CHECKPOINT_BYTES:,} bytes, SHA-256
  `{CHECKPOINT_SHA256}` (mirrored via OpenModelDB).
- Paper: Cheng Wan et al., *Swift Parameter-free Attention Network for Efficient
  Super-Resolution*, CVPR Workshops (NTIRE 2024),
  [arXiv:2311.12770](https://arxiv.org/abs/2311.12770).

## Licence

Licensed under the **Apache License 2.0** ([LICENSE](LICENSE),
https://www.apache.org/licenses/LICENSE-2.0). The credit is in [NOTICE](NOTICE).
Provided as is, without warranties. RAWmakase is not endorsed by the authors.

## Changes made

Converted from the original PyTorch checkpoint to a static `512x512 -> 1024x1024`
opset-{OPSET} ONNX graph with `scripts/models/export_span_x2.py`; the weights are
unchanged.

## Contract

- Input `input`, `[1, 3, 512, 512]` float32: RGB in `[0, 1]`. For RAW files RAWmakase
  applies green-anchored file-intrinsic white balance and pedestal-shifted reversible
  HDR log companding before tiling; for rendered files it maps from the pseudo-scene
  back to `[0, 1]` display-referred ProPhoto RGB.
- Output `output`, `[1, 3, 1024, 1024]` float32: 2x upscaled RGB in `[0, 1]`.
- RAWmakase tiles at 512 with 24 pixels of mirrored or real context on each side
  (core `464 -> 928`, strictly exceeding SPAN's 18 px receptive field radius) and runs
  on the CPU or, on Apple Silicon, CoreML's ML Program GPU in single precision.

## Files

| File | Bytes | SHA-256 |
|---|---|---|
| model_x2.onnx | {onnx_bytes:,} | `{onnx_sha}` |
| LICENSE | {APACHE_2_BYTES:,} | `{APACHE_2_SHA256}` |
| NOTICE | {notice_bytes:,} | `{notice_sha}` |
"""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out_dir", type=Path, help="Output directory for the 4 pack files")
    parser.add_argument(
        "--checkpoint",
        type=Path,
        default=None,
        help=f"Optional local path to {CHECKPOINT_NAME} (verified against pinned SHA-256)",
    )
    args = parser.parse_args()

    out_dir: Path = args.out_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    checkpoint = args.checkpoint or (out_dir / CHECKPOINT_NAME)
    download_verified(CHECKPOINT_URL, checkpoint, CHECKPOINT_BYTES, CHECKPOINT_SHA256)

    onnx_path = out_dir / "model_x2.onnx"
    export_onnx(checkpoint, onnx_path)
    onnx_bytes = onnx_path.stat().st_size
    onnx_sha = sha256_file(onnx_path)

    license_path = out_dir / "LICENSE"
    download_verified(APACHE_2_URL, license_path, APACHE_2_BYTES, APACHE_2_SHA256)

    notice_text = f"{CREDIT}\n".encode("utf-8")
    notice_path = out_dir / "NOTICE"
    notice_path.write_bytes(notice_text)
    notice_bytes = len(notice_text)
    notice_sha = sha256_bytes(notice_text)

    card_text = render_model_card(onnx_bytes, onnx_sha, notice_bytes, notice_sha).encode("utf-8")
    card_path = out_dir / "MODEL_CARD.md"
    card_path.write_bytes(card_text)
    card_bytes = len(card_text)
    card_sha = sha256_bytes(card_text)

    for name, size, sha in [
        ("model_x2.onnx", onnx_bytes, onnx_sha),
        ("LICENSE", APACHE_2_BYTES, APACHE_2_SHA256),
        ("NOTICE", notice_bytes, notice_sha),
        ("MODEL_CARD.md", card_bytes, card_sha),
    ]:
        print(f"{name:15s} {size:10d}  {sha}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
