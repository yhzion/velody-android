"""Surfaces as small files that a phone turns at 60 frames a second."""
from __future__ import annotations

import ctypes
import io
import json
import struct

import numpy as np
import torch
from meshoptimizer import encoder, optimizer, simplifier
from PIL import Image

from maker import Shape

# the binding forgot to declare this one: pointers and sizes as they come, but its error limit is a C float
simplifier.lib.meshopt_simplifyWithAttributes.argtypes = (
    [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t]
    + [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_float, ctypes.c_uint, ctypes.c_void_p])
simplifier.lib.meshopt_simplifyWithAttributes.restype = ctypes.c_size_t
FACES = 160_000
WHITE = 8  # the first pixels of the texture are white: there, a point shows its own colour


def lighten(shape: Shape, faces: int = FACES) -> Shape:
    """Only as many faces as a phone needs; form and colour edges are kept."""
    v = shape.vertices.cpu().numpy().astype(np.float32)
    f = shape.faces.cpu().numpy().astype(np.uint32).ravel()
    rgb = shape.rgb.cpu().numpy().astype(np.float32)
    out = np.zeros(len(f), np.uint32)
    n = simplifier.simplify_with_attributes(out, f, v, rgb, np.full(3, 0.25, np.float32), target_index_count=min(len(f), 3 * faces), target_error=0.02)
    used, f = np.unique(out[:n], return_inverse=True)
    put = lambda a: torch.from_numpy(a).cuda()
    return Shape(put(v[used]), put(f.reshape(-1, 3).astype(np.int64)), put(rgb[used]))


def linear(rgb: np.ndarray) -> np.ndarray:
    return np.where(rgb <= 0.04045, rgb / 12.92, ((rgb + 0.055) / 1.055) ** 2.4)


def glb(shape: Shape, normals: torch.Tensor, texture: np.ndarray, uv: torch.Tensor, seen: torch.Tensor, pose: list[float]) -> bytes:
    """One surface with one material. Faces whose points were all `seen` wear the texture, the others their own colours."""
    v, f, rgb, n, uv, seen = (x.cpu().numpy() for x in (shape.vertices, shape.faces, shape.rgb, normals, uv, seen))
    worn = seen[f].all(1)
    corner = (f + np.where(worn, 0, len(v))[:, None]).ravel()  # points on the border exist twice
    used, index = np.unique(corner, return_inverse=True)
    index = index.astype(np.uint32)
    own, at = used >= len(v), used % len(v)
    point = np.zeros(len(used), [("position", "<i2", 4), ("normal", "i1", 4), ("uv", "<u2", 2), ("colour", "<u2", 4)])
    point["position"][:, :3] = (v[at].clip(-1, 1) * 32767).round()
    point["normal"][:, :3] = (n[at] * 127).round()
    point["uv"] = (np.where(own[:, None], WHITE / 2 / len(texture), uv[at].clip(0, 1)) * 65535).round()
    point["colour"] = 65535
    point["colour"][:, :3] = (np.where(own[:, None], linear(rgb[at]), 1) * 65535).round()

    ordered = np.zeros_like(index)
    optimizer.optimize_vertex_cache(ordered, index, vertex_count=len(point))
    raw = point.view(np.uint8).reshape(len(point), -1)
    fetched = np.zeros_like(raw)
    optimizer.optimize_vertex_fetch(fetched, ordered, raw, vertex_count=len(raw), vertex_size=raw.shape[1])  # renumbers `ordered` too
    point = fetched.reshape(-1).view(point.dtype)

    blob, views, loose = io.BytesIO(), [], 0

    def view(data: bytes, **more) -> int:
        blob.write(b"\0" * (-blob.tell() % 4))
        views.append({"buffer": 0, "byteOffset": blob.tell(), "byteLength": len(data), **more})
        blob.write(data)
        return len(views) - 1

    def packed(data: bytes, count: int, stride: int, mode: str, target: int) -> int:
        nonlocal loose
        i = view(data)
        views[i] = {"buffer": 1, "byteOffset": loose, "byteLength": count * stride, "target": target,
                    **({"byteStride": stride} if mode == "ATTRIBUTES" else {}),
                    "extensions": {"EXT_meshopt_compression": {**views[i], "byteStride": stride, "count": count, "mode": mode}}}
        loose += count * stride
        return i

    encoder.encode_vertex_version(0)  # what the glTF extension understands
    encoder.encode_index_version(1)
    accessors = []
    for name, kind, shown in (("position", 5122, "VEC3"), ("normal", 5120, "VEC3"), ("uv", 5123, "VEC2"), ("colour", 5123, "VEC4")):
        data = np.ascontiguousarray(point[name])
        accessors.append({"bufferView": packed(encoder.encode_vertex_buffer(data), len(data), data[0].nbytes, "ATTRIBUTES", 34962),
                          "componentType": kind, "normalized": True, "count": len(data), "type": shown})
    accessors[0].update(min=point["position"][:, :3].min(0).tolist(), max=point["position"][:, :3].max(0).tolist())
    accessors.append({"bufferView": packed(encoder.encode_index_buffer(ordered, vertex_count=len(point)), len(ordered), 4, "TRIANGLES", 34963),
                      "componentType": 5125, "count": len(ordered), "type": "SCALAR"})
    picture = io.BytesIO()
    Image.fromarray(texture).save(picture, "JPEG", quality=92, subsampling=0)
    image = view(picture.getvalue())
    blob.write(b"\0" * (-blob.tell() % 4))
    needs = ["EXT_meshopt_compression", "KHR_mesh_quantization"]
    head = json.dumps({
        "asset": {"version": "2.0", "generator": "velody solidmaker", "extras": {"pose": pose}}, "extensionsUsed": needs, "extensionsRequired": needs,
        "buffers": [{"byteLength": blob.tell()}, {"byteLength": loose, "extensions": {"EXT_meshopt_compression": {"fallback": True}}}],
        "bufferViews": views, "accessors": accessors,
        "images": [{"bufferView": image, "mimeType": "image/jpeg"}], "samplers": [{"magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071}],
        "textures": [{"source": 0, "sampler": 0}],
        "materials": [{"doubleSided": True, "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 0.8}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "COLOR_0": 3}, "indices": 4, "material": 0}]}],
        "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0}, separators=(",", ":")).encode()
    head += b" " * (-len(head) % 4)
    body = blob.getvalue()
    return (struct.pack("<III", 0x46546C67, 2, 28 + len(head) + len(body)) + struct.pack("<II", len(head), 0x4E4F534A) + head
            + struct.pack("<II", len(body), 0x004E4942) + body)
