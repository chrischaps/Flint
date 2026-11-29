"""Writes tests/fixtures/models/Unindexed.glb, the fixture for primitives with no index buffer (#1342).

glTF 2.0 lets a primitive leave out `indices`: it is drawn from its vertices
in order, three to a triangle. One mesh, "card", on one node, with two
primitives:

  0  a flat 2 m card in the XZ plane, normal up (+Y): six vertices, two
     triangles, POSITION and NORMAL and no `indices`. Material "warm".
  1  two vertices and no `indices`: valid glTF, but no whole triangle.
     Flint's importer skips it and says so, naming the file.

(A primitive with no POSITION at all is refused by the gltf crate's
validation, so it never gets as far as the importer.)

Before #1342 the first panicked the renderer ("buffer slice can not be
empty"), and so would the second. Standard library only; run from
anywhere:

  python tools/test-models/unindexed.py
"""

import json
import struct
from pathlib import Path

HALF = 1.0


def pad4(data: bytes, fill: bytes = b"\0") -> bytes:
    return data + fill * (-len(data) % 4)


def main() -> None:
    blob = bytearray()
    views, accessors = [], []

    def add_view(data: bytes, target: int) -> int:
        offset = len(blob)
        blob.extend(pad4(data))
        views.append({"buffer": 0, "byteOffset": offset, "byteLength": len(data), "target": target})
        return len(views) - 1

    # Two triangles, counter-clockwise from above, so they face +Y in order
    a, b, c, d = (-HALF, -HALF), (-HALF, HALF), (HALF, HALF), (HALF, -HALF)
    corners = [a, b, c, a, c, d]
    positions = b"".join(struct.pack("<3f", x, 0.0, z) for x, z in corners)
    normals = struct.pack("<3f", 0.0, 1.0, 0.0) * len(corners)

    accessors.append({
        "bufferView": add_view(positions, 34962), "componentType": 5126,
        "count": len(corners), "type": "VEC3",
        "min": [-HALF, 0.0, -HALF], "max": [HALF, 0.0, HALF],
    })
    accessors.append({
        "bufferView": add_view(normals, 34962), "componentType": 5126,
        "count": len(corners), "type": "VEC3",
    })
    # The card's first two vertices, alone: a line's worth, not a triangle
    accessors.append({
        "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
        "min": [-HALF, 0.0, -HALF], "max": [-HALF, 0.0, HALF],
    })

    gltf = {
        "asset": {"version": "2.0", "generator": "flint tools/test-models/unindexed.py"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "card", "mesh": 0}],
        "meshes": [{
            "name": "card",
            "primitives": [
                {"attributes": {"POSITION": 0, "NORMAL": 1}, "material": 0},
                {"attributes": {"POSITION": 2}, "material": 0},
            ],
        }],
        "materials": [{
            "name": "warm",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.9, 0.55, 0.2, 1.0], "metallicFactor": 0.0, "roughnessFactor": 1.0,
            },
        }],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": len(blob)}],
    }
    js = pad4(json.dumps(gltf, separators=(",", ":")).encode(), b" ")
    bin_chunk = pad4(bytes(blob))
    total = 12 + 8 + len(js) + 8 + len(bin_chunk)
    out = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "models" / "Unindexed.glb"
    out.write_bytes(
        struct.pack("<4sII", b"glTF", 2, total)
        + struct.pack("<I4s", len(js), b"JSON") + js
        + struct.pack("<I4s", len(bin_chunk), b"BIN\0") + bin_chunk
    )
    print(f"wrote {out} ({total} bytes)")


if __name__ == "__main__":
    main()
