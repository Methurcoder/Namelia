"""Extract the PP-OCR alphabet from the pinned recognizer's ONNX metadata."""
from pathlib import Path
import sys


def varint(data, offset):
    value = 0
    for shift in range(0, 70, 7):
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7f) << shift
        if byte < 128:
            return value, offset
    raise ValueError("Invalid ONNX varint")


def strings(data):
    offset = 0
    while offset < len(data):
        key, offset = varint(data, offset)
        field, wire = key >> 3, key & 7
        if wire == 2:
            length, offset = varint(data, offset)
            end = offset + length
            if end > len(data):
                raise ValueError("Truncated ONNX field")
            yield field, data[offset:end]
            offset = end
        elif wire == 0:
            _, offset = varint(data, offset)
        elif wire in (1, 5):
            offset += 8 if wire == 1 else 4
        else:
            raise ValueError(f"Unsupported ONNX wire type {wire}")


model, output = map(Path, sys.argv[1:])
for field, value in strings(memoryview(model.read_bytes())):
    # ModelProto.metadata_props = 14, each entry has key = 1 and value = 2.
    if field == 14:
        entry = dict(strings(value))
        if entry.get(1) == b"character":
            output.write_bytes(entry[2])
            break
else:
    raise ValueError("OCR alphabet missing from ONNX metadata")
